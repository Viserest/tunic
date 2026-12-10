//! Starting a tree of apps.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use database::Database;
use node::Node;
use router::{AppInfo, ContextRouter, Feature, Mounted, component_address};
use utils::{Config, Context, Setting, Shutdown, Value};

use crate::app::{App, Inst, Running, acceptors_of, flatten};
use crate::features::all_features;
use crate::routes::{Target, Verb};

fn by_name() -> HashMap<String, Box<dyn Feature>> {
    all_features().into_iter().map(|f| (f.name().to_string(), f)).collect()
}

fn node_wanted(config: &Config, features: &[&dyn Feature]) -> bool {
    if config.bool("node.enabled") {
        return true;
    }
    let auto = !matches!(config.get("node.auto"), Some(Value::Bool(false)));
    auto && (config.int("node.port").is_some() || !config.list("node.join").is_empty() || features.iter().any(|f| f.wants_node(config)))
}

pub(crate) fn start(mut app: App, config: Config) -> Result<Running, String> {
    let mut acceptors = vec![];
    acceptors_of(&mut app, &mut acceptors);
    let mut insts: Vec<Inst> = vec![];
    flatten(app, "", "", &mut insts);
    let disabled: HashSet<String> = config.list("apps.disabled").into_iter().map(|p| p.trim_matches('/').to_string()).collect();
    insts.retain(|i| !disabled.contains(&i.path));

    let catalogue = by_name();
    // the order features are declared in (wallet before store, ...) is the order they start in
    let global: Vec<String> = all_features().iter().map(|f| f.name().to_string()).collect();
    let rank = |n: &str| global.iter().position(|g| g == n).unwrap_or(usize::MAX);
    let enabled_in = |i: &Inst| -> Vec<(String, Option<String>)> {
        let mut v: Vec<(String, Option<String>)> = vec![];
        if i.all {
            for n in &global {
                if !["database", "node", "router", "utils", "element"].contains(&n.as_str()) && config.bool(&format!("{n}.enabled")) {
                    v.push((n.clone(), None));
                }
            }
        }
        for (n, s) in &i.listed {
            // an explicit `--disable x` beats the code
            let off = config.is_set(&format!("{n}.enabled")) && !config.bool(&format!("{n}.enabled"));
            if !off && !v.iter().any(|(m, _)| m == n) {
                v.push((n.clone(), s.clone()));
            }
        }
        v
    };

    let shutdown = Shutdown::new();
    let mut root = Context::new(config.clone(), shutdown.clone(), "");

    // ---- which features run in which app
    struct Plan {
        order: Vec<String>,
        scopes: Vec<(String, String)>,
    }
    let mut plans = vec![];
    let mut running_names: Vec<String> = vec![];
    let mut all_enabled: HashSet<String> = HashSet::new();
    for i in &insts {
        let mut picked = enabled_in(i);
        picked.sort_by_key(|p| rank(&p.0));
        let names: Vec<String> = picked.iter().map(|p| p.0.clone()).chain(i.custom.iter().map(|c| c.name().to_string())).collect();
        let customs: HashMap<String, &dyn Feature> = i.custom.iter().map(|c| (c.name().to_string(), c.as_ref())).collect();
        // requirements of custom features come from either side
        let mut order = vec![];
        {
            let mut seen = HashSet::new();
            fn go(n: &str, cat: &HashMap<String, Box<dyn Feature>>, customs: &HashMap<String, &dyn Feature>, seen: &mut HashSet<String>, stack: &mut Vec<String>, out: &mut Vec<String>) -> Result<(), String> {
                if seen.contains(n) {
                    return Ok(());
                }
                if stack.iter().any(|s| s == n) {
                    return Err(format!("features require each other in a circle: {} -> {n}", stack.join(" -> ")));
                }
                let reqs: Vec<String> = match (customs.get(n), cat.get(n)) {
                    (Some(f), _) => f.requires().iter().map(|s| s.to_string()).collect(),
                    (_, Some(f)) => f.requires().iter().map(|s| s.to_string()).collect(),
                    _ => return Err(format!("unknown feature `{n}`")),
                };
                stack.push(n.to_string());
                for r in reqs {
                    go(&r, cat, customs, seen, stack, out)?;
                }
                stack.pop();
                seen.insert(n.to_string());
                out.push(n.to_string());
                Ok(())
            }
            for n in &names {
                go(n, &catalogue, &customs, &mut seen, &mut vec![], &mut order)?;
            }
        }
        for n in &order {
            running_names.push(format!("{}:{n}", i.path));
            all_enabled.insert(n.clone());
        }
        let scopes = picked.iter().filter_map(|(n, s)| s.clone().map(|s| (n.clone(), s))).collect();
        plans.push(Plan { order, scopes });
    }

    // ---- core features
    let mut core: Vec<Box<dyn Feature>> = tunic_core::features();
    let wanted: Vec<&dyn Feature> = insts
        .iter()
        .zip(&plans)
        .flat_map(|(i, p)| p.order.iter().filter_map(|n| catalogue.get(n).map(|f| f.as_ref())).chain(i.custom.iter().map(|c| c.as_ref())))
        .chain(core.iter().map(|c| c.as_ref()))
        .collect();
    let need_node = node_wanted(&config, &wanted);
    drop(wanted);
    core.retain(|f| match f.name() {
        "node" => need_node,
        "router" => config.bool("router.enabled"),
        _ => true,
    });
    core.sort_by_key(|f| f.priority());
    let mut core_enabled: Vec<String> = core.iter().map(|f| f.name().to_string()).collect();
    core_enabled.extend(all_enabled.iter().cloned());
    core_enabled.sort();
    core_enabled.dedup();
    root.set_enabled(core_enabled.clone());
    for (which, a) in acceptors {
        root.entry::<router::Acceptors>().0.insert(which, a);
    }
    for f in core.iter().filter(|f| f.priority() < 50) {
        f.start(&mut root).map_err(|e| format!("{}: {e}", f.name()))?;
    }
    let db: Database = root.get::<Database>().ok_or("the database did not start")?;
    let node: Option<Arc<Node>> = root.get::<Arc<Node>>();

    // ---- every app
    let mut children: Vec<Context> = vec![];
    let mut started: Vec<(usize, Vec<Box<dyn Feature>>)> = vec![];
    for (idx, (inst, plan)) in insts.iter_mut().zip(&plans).enumerate() {
        let mut cfg = config.clone();
        for (n, scope) in &plan.scopes {
            let key = format!("{n}.scope");
            if cfg.option(&key).is_none() {
                cfg.declare([Setting::str(&key, None, "database scope")]);
            }
            if !cfg.is_set(&key) {
                cfg.set_default(&key, Value::Str(scope.clone()))?;
            }
        }
        let mut ctx = Context::new(cfg, shutdown.clone(), &inst.path);
        ctx.provide(db.clone());
        if let Some(n) = &node {
            ctx.provide(n.clone());
        }
        ctx.set_enabled(plan.order.clone());
        let mut cat = by_name();
        let mut custom: HashMap<String, Box<dyn Feature>> = std::mem::take(&mut inst.custom).into_iter().map(|c| (c.name().to_string(), c)).collect();
        let mut feats: Vec<Box<dyn Feature>> = vec![];
        for n in &plan.order {
            feats.push(custom.remove(n).or_else(|| cat.remove(n)).ok_or_else(|| format!("unknown feature `{n}`"))?);
        }
        for f in &feats {
            f.start(&mut ctx).map_err(|e| format!("{} ({}): {e}", f.name(), if inst.path.is_empty() { "/" } else { &inst.path }))?;
        }
        for f in &feats {
            let mp = f.mount_point();
            let prefix = format!("/{}", [inst.base.trim_matches('/'), mp.trim_matches('/')].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("/"));
            let (ui, api) = (f.ui(&ctx), f.api(&ctx));
            ctx.component(&component_address(&inst.path, f.name(), "page"), ui.clone());
            ctx.component(&component_address(&inst.path, f.name(), "apis"), api.clone());
            let all = ui.merge(api);
            if prefix == "/" {
                ctx.mount(all);
            } else {
                ctx.mount_at(&prefix, all);
            }
            ctx.link(f.name(), &prefix);
        }
        started.push((idx, feats));
        children.push(ctx);
    }

    // ---- the routers of the apps (components of every app are known now)
    let mut components: BTreeMap<String, router::Router> = BTreeMap::new();
    for c in &mut children {
        components.extend(c.mounted().components.clone());
    }
    for (inst, ctx) in insts.iter().zip(children.iter_mut()) {
        for r in &inst.routers {
            let mut built = router::Router::new();
            for s in &r.specs {
                let path = s.path.as_str();
                built = match &s.target {
                    Target::Call(v, cb) => {
                        let cb = cb.clone();
                        let h = move |req: &router::Request| cb(req);
                        match v {
                            Verb::Get => built.get(path, h),
                            Verb::Post => built.post(path, h),
                            Verb::Put => built.put(path, h),
                            Verb::Delete => built.delete(path, h),
                        }
                        .tag(&s.scope)
                    }
                    Target::Instead(other) => {
                        let comp = components.get(other).ok_or_else(|| format!("router `{}`: `{other}` is not a published component (known: {})", r.name, components.keys().cloned().collect::<Vec<_>>().join(", ")))?;
                        built.merge(router::Router::new().nest(path, comp.clone()).retag(&s.scope))
                    }
                };
            }
            let prefix = format!("/{}", inst.base.trim_matches('/'));
            if prefix == "/" {
                ctx.mount(built);
            } else {
                ctx.mount_at(&prefix, built);
            }
            ctx.link(&format!("{}/{}", inst.path, r.name), &prefix);
        }
    }

    // ---- core pages, then hand everything to the router
    for f in core.iter().filter(|f| f.name() != "router") {
        let mp = f.mount_point();
        let (ui, api) = (f.ui(&root), f.api(&root));
        root.component(&component_address("", f.name(), "page"), ui.clone());
        root.component(&component_address("", f.name(), "apis"), api.clone());
        root.mount_at(&format!("/{}", mp.trim_matches('/')), ui.merge(api));
        root.link(f.name(), &format!("/{}", mp.trim_matches('/')));
    }
    let mut apps = vec![];
    for (inst, plan) in insts.iter().zip(&plans) {
        apps.push(AppInfo { path: inst.path.clone(), features: plan.order.clone() });
    }
    for c in &mut children {
        if let Some(m) = c.take::<Mounted>() {
            root.mounted().absorb(m);
        }
    }
    root.mounted().apps.extend(apps.clone());
    // a start page listing what runs, unless an app brings its own `/`
    let own_home = insts.iter().any(|i| i.routers.iter().any(|r| r.specs.iter().any(|s| s.path == "/" && matches!(s.target, Target::Call(Verb::Get, _)))));
    if !own_home {
        let mut links = root.mounted().links.clone();
        links.sort();
        links.dedup();
        root.mount(router::Router::new().get("/", move |req: &router::Request| {
            let mut p = element::Page::new("Tunic").add(element::heading(1, "Tunic"));
            for (title, path) in &links {
                p = p.add(element::link(path.clone(), title.clone()));
            }
            router::Response::page(req, &p)
        }).tag("home/public"));
    }
    for f in core.iter().filter(|f| f.priority() >= 50) {
        f.start(&mut root).map_err(|e| format!("{}: {e}", f.name()))?;
    }
    if let Some(f) = core.iter().find(|f| f.name() == "router") {
        let (ui, api) = (f.ui(&root), f.api(&root));
        root.mount_at(&format!("/{}", f.mount_point().trim_matches('/')), ui.merge(api));
    }

    // ---- go live
    for ((_, feats), ctx) in started.iter().zip(children.iter_mut()) {
        for f in feats {
            f.serve(ctx).map_err(|e| format!("{}: {e}", f.name()))?;
        }
    }
    for f in &core {
        f.serve(&mut root).map_err(|e| format!("{}: {e}", f.name()))?;
    }
    // features keep what they need; the instances are dropped here
    drop(started);
    Ok(Running { root, children, features: running_names, apps, shutdown })
}

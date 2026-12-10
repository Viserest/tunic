//! Router dashboard: apps -> routers -> routes, request analytics, live tag/access policy.

use std::sync::{Arc, RwLock};

use element::{Page, area, button, field, form, heading, section, table, text};
use utils::{Context, NetworkRule, Value, json_obj};

use crate::{Mounted, Policy, Request, Response, RouteStats, Router};

/// What the dashboard shows. Filled when the router goes live.
#[derive(Clone, Default)]
pub struct RouterView {
    pub mounted: Arc<RwLock<Mounted>>,
    pub stats: Arc<RwLock<Option<Arc<RouteStats>>>>,
    pub policy: Arc<RwLock<Policy>>,
}

fn view(ctx: &Context) -> RouterView {
    ctx.get::<RouterView>().unwrap_or_default()
}

fn rules_text(p: &Policy) -> String {
    p.access
        .iter()
        .map(|(pat, rules)| {
            format!(
                "{pat}={}",
                rules
                    .iter()
                    .map(|r| r.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn apply_form(policy: &RwLock<Policy>, fields: &[(String, String)]) -> Result<(), String> {
    let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let mut p = policy.write().unwrap_or_else(|e| e.into_inner());
    if let Some(all) = get("all_tags") {
        p.all_tags = matches!(all.trim(), "true" | "on" | "1" | "yes");
    }
    if let Some(tags) = get("tags") {
        p.tags = tags
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect();
    }
    if let Some(access) = get("access") {
        let mut parsed = vec![];
        for line in access.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (pat, nets) = line
                .split_once('=')
                .ok_or_else(|| format!("`{line}` must look like pattern=network,network"))?;
            let mut rules = vec![];
            for n in nets.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                rules.push(NetworkRule::parse(n).map_err(|e| format!("{pat}: {e}"))?);
            }
            parsed.push((pat.trim().to_string(), rules));
        }
        p.access = parsed;
    }
    Ok(())
}

pub fn ui(ctx: &Context) -> Router {
    let v = view(ctx);
    let v2 = v.clone();
    Router::new()
        .get("/", move |req: &Request| {
            let m = v.mounted.read().unwrap_or_else(|e| e.into_inner()).clone();
            let pol = v.policy.read().unwrap_or_else(|e| e.into_inner()).clone();
            let mut page = Page::new("Router").add(heading(1, "Router"));
            for app in &m.apps {
                let name = if app.path.is_empty() { "$" } else { &app.path };
                page = page.add(heading(2, format!("App {name}")));
                page = page.add(text(format!("features: {}", app.features.join(", "))));
                for (addr, r) in m.components.iter().filter(|(a, _)| {
                    let base = if app.path.is_empty() {
                        "$/".to_string()
                    } else {
                        format!("$/{}/", app.path)
                    };
                    a.starts_with(&base)
                        && app
                            .features
                            .iter()
                            .any(|f| a[base.len()..].starts_with(&f.replace('.', "/")))
                }) {
                    page = page.add(heading(3, addr.clone()));
                    page = page.add(table(
                        ["method", "path", "tag"],
                        r.describe()
                            .into_iter()
                            .map(|(m, p, t)| vec![m, p, t.unwrap_or_default()])
                            .collect::<Vec<_>>(),
                    ));
                }
            }
            page = page.add(heading(2, "Analytics"));
            if let Some(stats) = v.stats.read().unwrap_or_else(|e| e.into_inner()).clone() {
                let (tun, tun_err) = stats.tunneled();
                page = page.add(text(format!(
                    "{} requests, {tun} tunnelled to other nodes ({tun_err} failed)",
                    stats.total_hits()
                )));
                page = page.add(table(
                    ["method", "path", "tag", "hits", "4xx", "5xx"],
                    stats
                        .routes()
                        .into_iter()
                        .map(|((m, p), c)| {
                            vec![
                                m,
                                p,
                                c.tag.unwrap_or_default(),
                                c.hits.to_string(),
                                c.client_errors.to_string(),
                                c.server_errors.to_string(),
                            ]
                        })
                        .collect::<Vec<_>>(),
                ));
            }
            page = page.add(heading(2, "Configuration"));
            page = page.add(section([form(
                "/router/policy",
                [
                    field("serve every tag (true/false)", "all_tags", pol.all_tags.to_string()),
                    field("enabled tag patterns (comma separated)", "tags", pol.tags.join(",")),
                    area("access rules (pattern=network,network per line)", "access", rules_text(&pol)),
                    button("Update"),
                ],
            )]));
            Response::page(req, &page)
        })
        .tagged("router/admin")
        .merge(
            Router::new()
                .post("/policy", move |req: &Request| {
                    match apply_form(&v2.policy, &req.form()) {
                        Ok(()) => Response::redirect("/router"),
                        Err(e) => Response::bad_request(e),
                    }
                })
                .tagged("router/admin"),
        )
}

pub fn api(ctx: &Context) -> Router {
    let v = view(ctx);
    let (v1, v2, v3) = (v.clone(), v.clone(), v);
    Router::new()
        .get("/routes", move |_: &Request| {
            let m = v1.mounted.read().unwrap_or_else(|e| e.into_inner()).clone();
            let mut out = vec![];
            for (addr, r) in &m.components {
                for (method, path, tag) in r.describe() {
                    out.push(json_obj! {"component" => addr.as_str(), "method" => method, "path" => path, "tag" => tag.unwrap_or_default()});
                }
            }
            Response::json(&Value::Array(out))
        })
        .get("/stats", move |_: &Request| {
            let stats = v2.stats.read().unwrap_or_else(|e| e.into_inner()).clone();
            let Some(stats) = stats else {
                return Response::json(&json_obj! {"requests" => 0});
            };
            let (tun, tun_err) = stats.tunneled();
            let routes: Vec<Value> = stats
                .routes()
                .into_iter()
                .map(|((m, p), c)| json_obj! {"method" => m, "path" => p, "tag" => c.tag.unwrap_or_default(), "hits" => c.hits, "client_errors" => c.client_errors, "server_errors" => c.server_errors})
                .collect();
            Response::json(&json_obj! {"requests" => stats.total_hits(), "tunneled" => tun, "tunnel_errors" => tun_err, "routes" => Value::Array(routes)})
        })
        .get("/policy", {
            let v = v3.clone();
            move |_: &Request| {
                let p = v.policy.read().unwrap_or_else(|e| e.into_inner()).clone();
                Response::json(&json_obj! {"all_tags" => p.all_tags, "tags" => Value::Array(p.tags.iter().map(|t| Value::Str(t.clone())).collect()), "access" => rules_text(&p)})
            }
        })
        .put("/policy", move |req: &Request| {
            let Ok(body) = req.json() else {
                return Response::bad_request("expected json");
            };
            let mut fields = vec![];
            if let Some(b) = body.get("all_tags").and_then(|v| v.as_bool()) {
                fields.push(("all_tags".to_string(), b.to_string()));
            }
            if let Some(a) = body.get("tags").and_then(|v| v.as_array()) {
                fields.push((
                    "tags".into(),
                    a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(","),
                ));
            }
            if let Some(a) = body.get("access").and_then(|v| v.as_str()) {
                fields.push(("access".into(), a.to_string()));
            }
            match apply_form(&v3.policy, &fields) {
                Ok(()) => Response::ok_msg("updated"),
                Err(e) => Response::bad_request(e),
            }
        })
        .tagged("router/admin")
}

/// Publish the live view of a started router to the dashboard.
pub fn publish_view(ctx: &mut Context, mounted: &Mounted, stats: Arc<RouteStats>, policy: Arc<RwLock<Policy>>) {
    let v = ctx.entry::<RouterView>();
    *v.mounted.write().unwrap_or_else(|e| e.into_inner()) = mounted.clone();
    *v.stats.write().unwrap_or_else(|e| e.into_inner()) = Some(stats);
    v.policy = policy;
}

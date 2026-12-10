use std::sync::Arc;
use std::time::Duration;

use database::ContextDb;
use node::ContextNode;
use router::{FeatureTrait, Request, Response, Router};
use user::Users;
use utils::{Context, Setting};

use crate::{Scheduler, SchedulerConfig, TaskRegistry, Worker, WorkerConfig, router};

pub struct SchedulerFeature;

impl SchedulerFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        let Some(s) = ctx.get::<Arc<Scheduler>>() else {
            return (Router::new(), Router::new());
        };
        // with accounts available only administrators may use the dashboard and job API
        type Guard = Arc<dyn Fn(&Request) -> Option<Response> + Send + Sync>;
        let guard: Option<Guard> = ctx.get::<Users>().map(|u| {
            Arc::new(move |req: &Request| match u.from_request(req) {
                None => Some(Response::unauthorized()),
                Some(me) if !me.is_admin => Some(Response::forbidden()),
                Some(_) => None,
            }) as Guard
        });
        router(s, guard).strip_prefix("/hpc").partition(|pat, _| pat != "/")
    }
}

impl FeatureTrait for SchedulerFeature {
    fn name(&self) -> &str {
        "hpc.scheduler"
    }
    fn description(&self) -> &str {
        "HPC job scheduler: queue, leases, retries, batches (workers join through the mesh)"
    }
    fn needs_node(&self) -> bool {
        true
    }
    fn mount_point(&self) -> String {
        "/hpc".into()
    }
    fn settings(&self) -> Vec<Setting> {
        let d = SchedulerConfig::default();
        vec![
            Setting::str("hpc.scope", Some("hpc"), "database scope this feature stores its data in"),
            Setting::str("hpc.cluster", None, "cluster name: this scheduler only serves workers of the same cluster"),
            Setting::int("hpc.scheduler.lease-secs", Some(d.lease_secs as i64), "a claimed job returns to the queue after this many silent seconds"),
            Setting::int("hpc.scheduler.max-attempts", Some(d.max_attempts as i64), "tries per job before it is marked failed"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let node = ctx.node().ok_or("hpc.scheduler needs the node")?;
        let d = SchedulerConfig::default();
        let cfg = SchedulerConfig {
            lease_secs: ctx.config.int("hpc.scheduler.lease-secs").map(|v| v.max(1) as u64).unwrap_or(d.lease_secs),
            max_attempts: ctx.config.int("hpc.scheduler.max-attempts").map(|v| v.max(1) as u32).unwrap_or(d.max_attempts),
            ..d
        };
        let s = Scheduler::new(ctx.scope("hpc", "hpc")?, cfg).map_err(|e| e.to_string())?;
        s.attach_cluster(&node, ctx.config.str("hpc.cluster").as_deref().unwrap_or(""));
        let reaper = s.start_reaper(&ctx.shutdown);
        ctx.spawn(reaper);
        ctx.provide(s);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        Self::split(ctx).0
    }
    fn api(&self, ctx: &Context) -> Router {
        Self::split(ctx).1
    }
}

pub struct WorkerFeature;

impl FeatureTrait for WorkerFeature {
    fn name(&self) -> &str {
        "hpc.worker"
    }
    fn description(&self) -> &str {
        "HPC worker: pulls jobs from a scheduler on the mesh; needs no open port"
    }
    fn needs_node(&self) -> bool {
        true
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("hpc.worker.name", None, "worker name (default: worker-<node id>)"),
            Setting::int("hpc.worker.threads", Some(0), "parallel jobs (0 = number of CPUs)"),
            Setting::list("hpc.worker.kinds", "only run these job kinds (default: all registered tasks)"),
            Setting::str("hpc.worker.scheduler", None, "scheduler address (default: any mesh peer with the hpc-scheduler role)"),
            Setting::str("hpc.cluster", None, "cluster name: only use schedulers of this cluster"),
            Setting::int("hpc.worker.poll-ms", Some(500), "pause between claims when the queue is empty"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        let node = ctx.node().ok_or("hpc.worker needs the node")?;
        let tasks = ctx.get::<TaskRegistry>().unwrap_or_else(TaskRegistry::new);
        let d = WorkerConfig::default();
        let threads = ctx.config.int("hpc.worker.threads").filter(|t| *t > 0).map(|t| t as usize).unwrap_or(d.threads);
        let cfg = WorkerConfig {
            name: ctx.config.str("hpc.worker.name").unwrap_or_default(),
            threads,
            kinds: ctx.config.list("hpc.worker.kinds"),
            poll_interval: Duration::from_millis(ctx.config.int("hpc.worker.poll-ms").unwrap_or(500).max(10) as u64),
            scheduler: ctx.config.str("hpc.worker.scheduler"),
            cluster: ctx.config.str("hpc.cluster").unwrap_or_default(),
            ..d
        };
        for h in Worker::new(node, tasks, cfg).start(&ctx.shutdown) {
            ctx.spawn(h);
        }
        Ok(())
    }
    /// A worker has no pages of its own; its UI is a status page.
    fn ui(&self, _ctx: &Context) -> Router {
        Router::new().get("/", |_: &Request| Response::html("<h1>HPC worker</h1><p>Pulling jobs from the mesh.</p>")).tag("hpc.worker/status")
    }
    fn api(&self, _ctx: &Context) -> Router {
        Router::new().get("/status", |_: &Request| Response::json(&utils::json_obj! {"running" => true})).tag("hpc.worker/apis")
    }
}

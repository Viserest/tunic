use database::ContextDb;
use std::path::PathBuf;

use router::{FeatureTrait, Router};
use user::ContextUsers;
use utils::{Context, Setting};

use crate::{Drive, DriveConfig, router};
use user::Users;

fn mb(v: Option<i64>) -> u64 {
    v.unwrap_or(0).max(0) as u64 * 1024 * 1024
}

pub struct DriveFeature;

impl DriveFeature {
    fn split(ctx: &Context) -> (Router, Router) {
        match (ctx.get::<Drive>(), ctx.get::<Users>()) {
            (Some(d), Some(u)) => {
                let (ui, api) = router(d.clone(), u.clone()).components("/storage");
                (ui.merge(page(d, u)), api)
            }
            _ => (Router::new(), Router::new()),
        }
    }
}

impl FeatureTrait for DriveFeature {
    fn name(&self) -> &str {
        "drive"
    }
    fn description(&self) -> &str {
        "file storage with sharing permissions, revisions and node-to-node transfers"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn mount_point(&self) -> String {
        "/storage".into()
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("drive.scope", Some("drive"), "database scope this feature stores its data in"),
            Setting::str("drive.files-dir", None, "where file contents are stored (default: <data.dir>/files)"),
            Setting::int("drive.max-file-mb", Some(64), "largest accepted upload in MiB"),
            Setting::int("drive.quota-mb", Some(0), "per-user storage quota in MiB (0 = unlimited)"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("drive")?;
        let dir = ctx.config.str("drive.files-dir").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(ctx.config.str("data.dir").unwrap_or_else(|| "data".into())).join("files")
        });
        let cfg = DriveConfig {
            max_file_bytes: mb(ctx.config.int("drive.max-file-mb")).max(1),
            quota_bytes: mb(ctx.config.int("drive.quota-mb")),
        };
        let d = Drive::new(ctx.scope("drive", "drive")?, dir, cfg).map_err(|e| e.to_string())?;
        ctx.provide(d);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        Self::split(ctx).0
    }
    fn api(&self, ctx: &Context) -> Router {
        Self::split(ctx).1
    }
}

/// `/`: the folders and files of the logged in user, with links to download them. Uploading is
/// binary and goes through the api (`POST /storage/files`).
fn page(drive: Drive, users: Users) -> Router {
    use element::{Page, heading, link, table, text};
    use router::{Request, Response};
    Router::new()
        .get("/", move |req: &Request| {
            let Some(me) = users.from_request(req) else { return Response::unauthorized() };
            let dir = req.query_param("dir").and_then(database::Uuid::parse);
            let Ok((dirs, files)) = drive.list(&me.id, dir) else { return Response::not_found() };
            let mut p = Page::new("Storage").add(heading(1, "Storage")).add(text("Upload with POST /storage/files (binary body)."));
            for d in &dirs {
                p = p.add(link(format!("/storage?dir={}", d.id), format!("{}/", d.name)));
            }
            let rows: Vec<Vec<String>> = files.iter().map(|f| vec![f.name.clone(), f.content_type.clone(), f.size.to_string(), utils::unix_to_date(f.updated_at)]).collect();
            p = p.add(table(["Name", "Type", "Bytes", "Changed"], rows));
            for f in &files {
                p = p.add(link(format!("/storage/files/{}", f.id), format!("Download {}", f.name)));
            }
            Response::page(req, &p)
        })
        .tagged("drive/page")
}

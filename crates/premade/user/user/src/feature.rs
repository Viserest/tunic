//! The `user` feature: accounts, sessions and the dashboards over them.

use router::{FeatureTrait, Router};
use utils::{Context, Setting};

use crate::{Users, UsersConfig, router};

pub struct UserFeature;

/// `ctx.users()` for features that need accounts.
pub trait ContextUsers {
    /// The user service, or an error naming the feature that needs it.
    fn users(&self, who: &str) -> Result<Users, String>;
}

impl ContextUsers for Context {
    fn users(&self, who: &str) -> Result<Users, String> {
        self.get::<Users>()
            .ok_or_else(|| format!("`{who}` needs the `user` feature"))
    }
}

impl FeatureTrait for UserFeature {
    fn name(&self) -> &str {
        "user"
    }
    fn description(&self) -> &str {
        "accounts, login sessions, user administration, LDAP directory"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn settings(&self) -> Vec<Setting> {
        let d = UsersConfig::default();
        vec![
            Setting::str("user.scope", Some("user"), "database scope this feature stores its data in"),
            Setting::str("user.admin-name", Some("admin"), "name of the administrator created on first start"),
            Setting::str("user.admin-password", None, "password of that administrator (generated and printed once when unset)"),
            Setting::int("user.session-ttl", Some(d.session_ttl as i64), "login session lifetime in seconds"),
            Setting::int("user.min-password-len", Some(d.min_password_len as i64), "shortest accepted password"),
            Setting::int("user.password-iterations", Some(d.password_iterations as i64), "PBKDF2-HMAC-SHA256 iterations for new password hashes"),
            Setting::int("user.ldap-port", None, "port of the LDAP server (off without it)"),
            Setting::str("user.ldap-bind", Some("127.0.0.1"), "address the LDAP server listens on"),
            Setting::str("user.ldap-base", Some("dc=tunic"), "base DN of the directory"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        use database::ContextDb;
        let d = UsersConfig::default();
        let cfg = UsersConfig {
            session_ttl: ctx.config.int("user.session-ttl").map(|v| v.max(60) as u64).unwrap_or(d.session_ttl),
            min_password_len: ctx.config.int("user.min-password-len").map(|v| v.max(1) as usize).unwrap_or(d.min_password_len),
            password_iterations: ctx.config.int("user.password-iterations").map(|v| v.max(1) as u32).unwrap_or(d.password_iterations),
            ..d
        };
        let users = Users::with_config(ctx.scope("user", "user")?, cfg).map_err(|e| e.to_string())?;
        if users.count() == 0 {
            let name = ctx.config.str("user.admin-name").unwrap_or_else(|| "admin".into());
            let (pw, generated) = match ctx.config.str("user.admin-password") {
                Some(p) => (p, false),
                None => (utils::text::to_hex(&utils::random_bytes(12)), true),
            };
            users
                .create_user(&name, &pw, true)
                .map_err(|e| format!("cannot create the first administrator: {e}"))?;
            if generated {
                eprintln!("tunic: created administrator `{name}` with generated password `{pw}` (change it; it is not shown again)");
            } else {
                eprintln!("tunic: created administrator `{name}`");
            }
        }
        if let Some(port) = ctx.config.int("user.ldap-port") {
            let addr = format!(
                "{}:{}",
                ctx.config.str("user.ldap-bind").unwrap_or_else(|| "127.0.0.1".into()),
                port
            );
            let base = ctx.config.str("user.ldap-base").unwrap_or_else(|| "dc=tunic".into());
            let s = crate::ldap::LdapServer::start(users.clone(), &addr, &base, &ctx.shutdown)
                .map_err(|e| format!("ldap on {addr}: {e}"))?;
            ctx.provide(crate::ldap::LdapAddr(s.addr));
            ctx.spawn(std::thread::spawn(move || s.join()));
        }
        ctx.provide(users);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match ctx.get::<Users>() {
            Some(u) => split(router(u, "/user")).0,
            None => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match ctx.get::<Users>() {
            Some(u) => split(router(u, "/user")).1,
            None => Router::new(),
        }
    }
}

/// `(ui, api)`: login/home pages versus the programmatic account endpoints.
fn split(r: Router) -> (Router, Router) {
    r.partition(|pat, _| {
        matches!(pat, "/me" | "/logout" | "/reset-password") || pat.starts_with("/users")
    })
}

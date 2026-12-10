//! # Git server
//!
//! An abstraction on top of `git`. Tunic keeps repository records (owner, visibility, access
//! lists, branch protection) next to bare repositories in a storage directory, and the dashboard
//! shows the health of the service.
//!
//! Implemented: bare repository creation/deletion/archiving (`git init --bare`), validation of
//! names and branches, access checks ([`Repo::can`]), sizes and last activity, backups with
//! `git bundle`, status. **Not implemented:** the transport itself (SSH / smart-HTTP). Serve the
//! repositories in `git.dir` with `sshd` or `git http-backend` and use [`Repo::can`] as the policy.
//!
//! * UI `/git`, API `/git/...`: administrators only.

mod feature;

use std::path::{Path, PathBuf};
use std::process::Command;

use database::{Record, Uuid};

pub use feature::{GitFeature, GitState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    None,
    Read,
    Write,
    Admin,
}

impl Access {
    pub fn parse(s: &str) -> Option<Access> {
        Some(match s {
            "read" => Access::Read,
            "write" => Access::Write,
            "admin" => Access::Admin,
            "none" => Access::None,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Repo {
    pub id: Uuid,
    pub name: String,
    #[record(default)]
    pub description: String,
    /// Owner (user or organization name).
    pub owner: String,
    /// `private`, `internal` or `public`.
    pub visibility: String,
    pub default_branch: String,
    /// `alice:write`, `team-x:read`.
    pub access: Vec<String>,
    /// Branches nobody may force-push to or delete.
    pub protected_branches: Vec<String>,
    #[record(default)]
    pub archived: bool,
    #[record(default)]
    pub created_at: u64,
}

pub fn valid_repo_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 100
        && !n.starts_with(['.', '-'])
        && !n.contains("..")
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_branch(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 100
        && !n.starts_with(['-', '/', '.'])
        && !n.ends_with(['/', '.'])
        && !n.contains("..")
        && !n.contains("//")
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

impl Repo {
    /// What `user` (and the teams listed in `teams`) may do. The owner is an administrator;
    /// `public` repositories can be read by anyone, `internal` by every signed-in user.
    pub fn can(&self, user: Option<&str>, teams: &[String]) -> Access {
        if self.archived {
            // archived repositories are read-only for everyone who could read them
            let a = Repo { archived: false, ..self.clone() }.can(user, teams);
            return a.min(Access::Read);
        }
        let mut best = match (self.visibility.as_str(), user) {
            ("public", _) => Access::Read,
            ("internal", Some(_)) => Access::Read,
            _ => Access::None,
        };
        if let Some(u) = user {
            if u == self.owner {
                return Access::Admin;
            }
            for e in &self.access {
                if let Some((who, a)) = e.split_once(':') {
                    if (who == u || teams.iter().any(|t| t == who)) && Access::parse(a).is_some_and(|a| a > best) {
                        best = Access::parse(a).unwrap();
                    }
                }
            }
        }
        best
    }

    /// Whether a push that rewrites or deletes `branch` is refused by branch protection.
    pub fn blocks_force_push(&self, branch: &str) -> bool {
        self.protected_branches.iter().any(|p| p == branch)
    }
}

/// Path of the bare repository `name` below `dir`.
pub fn repo_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.git"))
}

pub fn git(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut c = Command::new("git");
    c.args(args);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    let o = c.output().map_err(|e| format!("git: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

pub fn git_version() -> Option<String> {
    git(&["--version"], None).ok()
}

/// Create the bare repository.
pub fn init_bare(dir: &Path, name: &str, branch: &str) -> Result<PathBuf, String> {
    if !valid_repo_name(name) {
        return Err("repository names use letters, digits, - _ . (max 100)".into());
    }
    if !valid_branch(branch) {
        return Err("invalid branch name".into());
    }
    let p = repo_path(dir, name);
    if p.exists() {
        return Err("a repository with this name exists".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let initial = format!("--initial-branch={branch}");
    git(&["init", "--bare", &initial, &p.to_string_lossy()], None)?;
    Ok(p)
}

/// Total size in bytes of a directory tree.
pub fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Seconds since the epoch of the last change inside the repository (refs and objects).
pub fn last_activity(p: &Path) -> u64 {
    fn walk(p: &Path, best: &mut u64) {
        let Ok(rd) = std::fs::read_dir(p) else { return };
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if let Ok(t) = m.modified().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).map_err(|e| std::io::Error::other(e))) {
                    *best = (*best).max(t.as_secs());
                }
                if m.is_dir() {
                    walk(&e.path(), best);
                }
            }
        }
    }
    let mut b = 0;
    walk(p, &mut b);
    b
}

/// Write a `git bundle` of every ref to `out` (a restorable backup).
pub fn backup_bundle(repo: &Path, out: &Path) -> Result<(), String> {
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    git(&["bundle", "create", &out.to_string_lossy(), "--all"], Some(repo)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(vis: &str) -> Repo {
        Repo {
            id: Uuid::new_v4(),
            name: "x".into(),
            description: String::new(),
            owner: "alice".into(),
            visibility: vis.into(),
            default_branch: "main".into(),
            access: vec!["bob:write".into(), "devs:admin".into()],
            protected_branches: vec!["main".into()],
            archived: false,
            created_at: 0,
        }
    }

    #[test]
    fn names_and_branches() {
        assert!(valid_repo_name("my-repo_1.x") && !valid_repo_name("../x") && !valid_repo_name("a b") && !valid_repo_name(".hidden"));
        assert!(valid_branch("feature/x-1") && !valid_branch("a..b") && !valid_branch("-rf") && !valid_branch("x/"));
    }

    #[test]
    fn access_rules() {
        let r = repo("private");
        assert_eq!(r.can(None, &[]), Access::None);
        assert_eq!(r.can(Some("carol"), &[]), Access::None);
        assert_eq!(r.can(Some("alice"), &[]), Access::Admin);
        assert_eq!(r.can(Some("bob"), &[]), Access::Write);
        assert_eq!(r.can(Some("carol"), &["devs".into()]), Access::Admin);
        assert_eq!(repo("internal").can(Some("carol"), &[]), Access::Read);
        assert_eq!(repo("internal").can(None, &[]), Access::None);
        assert_eq!(repo("public").can(None, &[]), Access::Read);
        let mut a = repo("private");
        a.archived = true;
        assert_eq!(a.can(Some("alice"), &[]), Access::Read, "archived is read only");
        assert!(r.blocks_force_push("main") && !r.blocks_force_push("dev"));
    }

    #[test]
    fn bare_repo_and_backup() {
        if git_version().is_none() {
            eprintln!("git not installed; skipping");
            return;
        }
        let d = std::env::temp_dir().join(format!("tunic-git-{}", Uuid::new_v4()));
        let p = init_bare(&d, "demo", "trunk").unwrap();
        assert!(p.join("HEAD").exists());
        assert!(std::fs::read_to_string(p.join("HEAD")).unwrap().contains("trunk"));
        assert!(init_bare(&d, "demo", "main").is_err(), "duplicate");
        assert!(init_bare(&d, "../evil", "main").is_err());
        assert!(dir_size(&p) > 0 && last_activity(&p) > 0);
        // an empty repository has nothing to bundle: the error is reported, not hidden
        assert!(backup_bundle(&p, &d.join("b.bundle")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}

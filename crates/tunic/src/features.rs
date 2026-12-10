//! Which features an app can switch on, in the two shapes of the library API:
//!
//! * function method: `App::tunic("tunic").user().storage().store()`
//! * structure method: `App::tunic_with("tunic", Features { user: Opt::User { scope: "user" }, ..Default::default() })`
//!
//! Both come from the same list ([`catalogue!`]), so they cannot drift apart. The `scope` of an
//! [`Opt`] is the database scope the feature keeps its data in, below the path of the app.

use crate::app::App;

macro_rules! catalogue {
    ($($method:ident, $Variant:ident, $name:expr;)*) => {
        /// A feature switched on, with the database scope it uses. `Off` is the default.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum Opt {
            #[default]
            Off,
            $($Variant { scope: &'static str },)*
        }

        impl Opt {
            /// `(feature name, scope)`; `None` for `Off`.
            pub fn feature(&self) -> Option<(&'static str, &'static str)> {
                match self {
                    Opt::Off => None,
                    $(Opt::$Variant { scope } => Some(($name, *scope)),)*
                }
            }
        }

        /// One field per feature; every field has to hold its own `Opt` variant (or `Off`).
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct Features {
            $(pub $method: Opt,)*
        }

        impl Features {
            /// The enabled `(feature, scope)` pairs; a field holding another feature's `Opt` is an error.
            pub fn resolve(&self) -> Result<Vec<(&'static str, &'static str)>, String> {
                let mut v = vec![];
                $(
                    if let Some((name, scope)) = self.$method.feature() {
                        if name != $name {
                            return Err(format!("Features::{} holds an option of `{name}`", stringify!($method)));
                        }
                        v.push((name, scope));
                    }
                )*
                v.dedup();
                Ok(v)
            }
        }

        /// `(method, feature name)` of every feature.
        pub const CATALOGUE: &[(&str, &str)] = &[$((stringify!($method), $name),)*];

        impl App {
            $(
                #[doc = concat!("Switch on the `", $name, "` feature in this app.")]
                pub fn $method(self) -> App {
                    self.with_feature($name, None)
                }
            )*
        }
    };
}

catalogue! {
    user, User, "user";
    contacts, Contacts, "contacts";
    calling, Calling, "calling";
    messaging, Messaging, "messaging";
    email, Email, "email";
    calendar, Calendar, "calendar";
    social_media, SocialMedia, "social-media";
    wallet, Wallet, "wallet";
    maps, Maps, "maps";
    storage, Storage, "drive";
    documents, Documents, "documents";
    spreadsheet, Spreadsheet, "spreadsheet";
    presentation, Presentation, "presentation";
    illistrator, Illistrator, "illustrator";
    illustrator, Illustrator, "illustrator";
    media, Media, "media";
    habits, Habits, "habits";
    food, Food, "food";
    workout, Workout, "workout";
    hpc_scheduler, HpcScheduler, "hpc.scheduler";
    hpc_worker, HpcWorker, "hpc.worker";
    games, Games, "games";
    intelligence, Intelligence, "intelligence";
    hiring, Hiring, "hiring";
    store, Store, "store";
    containers, Containers, "containers";
    vnc, Vnc, "vnc";
    ssh, Ssh, "ssh";
    vpn, Vpn, "vpn";
    git, Git, "git";
    tor_node, TorNode, "tor-node";
    i2p_router, I2pRouter, "i2p-router";
    jellyfin, Jellyfin, "jellyfin";
    xmpp, Xmpp, "xmpp";
    signal, Signal, "signal";
    simplex, Simplex, "simplex";
}

/// Every feature that exists, core first, then premade, then third party. Fresh instances.
pub fn all_features() -> Vec<Box<dyn router::Feature>> {
    let mut v = tunic_core::features();
    v.extend(tunic_premade::features());
    v.extend(tunic_third_party::features());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalogue_entry_is_a_real_feature_and_every_feature_is_listed() {
        let real: Vec<String> = all_features().iter().map(|f| f.name().to_string()).collect();
        for (m, n) in CATALOGUE {
            assert!(real.iter().any(|r| r == n), "`{m}` names unknown feature `{n}`");
        }
        for r in &real {
            if !["database", "node", "router", "utils", "element"].contains(&r.as_str()) {
                assert!(CATALOGUE.iter().any(|(_, n)| n == r), "feature `{r}` has no App method");
            }
        }
        let mut names = real.clone();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), real.len(), "feature names are unique");
    }

    #[test]
    fn structure_method_checks_its_fields() {
        let ok = Features { user: Opt::User { scope: "u" }, store: Opt::Store { scope: "s" }, ..Default::default() };
        assert_eq!(ok.resolve().unwrap(), vec![("user", "u"), ("store", "s")]);
        let bad = Features { user: Opt::Store { scope: "s" }, ..Default::default() };
        assert!(bad.resolve().unwrap_err().contains("user"));
    }
}

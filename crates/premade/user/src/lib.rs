//! All user crates: re-exports every crate of the group and lists their features.

pub use user;
pub use contacts;
pub use calling;
pub use messaging;
pub use email;
pub use calendar;
pub use social_media;
pub use wallet;
pub use maps;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(user::UserFeature));
    v.push(Box::new(contacts::ContactsFeature));
    v.push(Box::new(calling::CallingFeature));
    v.push(Box::new(messaging::MessagingFeature));
    v.push(Box::new(email::EmailFeature));
    v.push(Box::new(calendar::CalendarFeature));
    v.push(Box::new(social_media::SocialFeature));
    v.push(Box::new(wallet::WalletFeature));
    v.push(Box::new(maps::MapsFeature));
    v
}

//! # Social media
//!
//! A way to publish files that live in Drive, with a personalised "for you" feed.
//!
//! * Post kinds ([`Kind`]): `microblog` (text), `marketplace` (description + image files), `short`
//!   (short video / image set) and `video` (long video).
//! * A post's text is markdown. Media are Drive file ids. [`SocialMedia::quick_post`] is the one-step flow:
//!   write markdown, save it to Drive as `post-<id>.md`, publish.
//! * The feed ([`SocialMedia::feed`]) is ranked by [`algo`]: topic matrices, view time, user-provided matrix
//!   and sway.
//!
//! API: `/social-media/{posts,quick,feed,search,view,preferences}`. UI: `/social-media` (feed),
//! `/social-media/search`, `/social-media/new`.

pub mod algo;
mod feature;

use database::{Database, DbError, Record, Table, Uuid};
use drive::Drive;
use user::Owned;
use utils::unix_now;

use algo::Matrix;

pub use feature::{ContextSocial, SocialFeature, api, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Microblog,
    Marketplace,
    Short,
    Video,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "microblog" | "text" => Kind::Microblog,
            "marketplace" => Kind::Marketplace,
            "short" | "short-form" => Kind::Short,
            "video" => Kind::Video,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Microblog => "microblog",
            Kind::Marketplace => "marketplace",
            Kind::Short => "short",
            Kind::Video => "video",
        }
    }
}

/// Longest markdown text of a post.
pub const MAX_TEXT: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Post {
    pub id: Uuid,
    pub owner: Uuid,
    pub kind: String,
    /// Markdown.
    pub text: String,
    /// Drive file ids (the markdown file of a quick post, images, video).
    pub media: Vec<Uuid>,
    pub tags: Vec<String>,
    /// Topic matrix, see [`algo::topics_of`].
    pub topics: Matrix,
    #[record(default)]
    pub views: u64,
    #[record(default)]
    pub created_at: u64,
}

impl Owned for Post {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

/// What the algorithm knows about a user. `id` is the user's id.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct Profile {
    pub id: Uuid,
    /// Learned matrix.
    pub learned: Matrix,
    /// Matrix the user set by hand.
    pub provided: Matrix,
    /// 0.0 (ignore provided) ..= 1.0 (provided overrides learned).
    #[record(default)]
    pub sway: f64,
    /// Average view time in seconds over `views` (outliers excluded).
    #[record(default)]
    pub average_view: f64,
    #[record(default)]
    pub views: u64,
}

#[derive(Clone)]
pub struct SocialMedia {
    pub posts: Table<Post>,
    pub profiles: Table<Profile>,
}

impl SocialMedia {
    pub fn new(db: Database) -> Result<SocialMedia, DbError> {
        Ok(SocialMedia { posts: Table::new(db.clone())?, profiles: Table::new(db)? })
    }

    pub fn publish(&self, owner: Uuid, kind: &str, text: &str, media: Vec<Uuid>, tags: Vec<String>) -> Result<Post, String> {
        let kind = Kind::parse(kind).ok_or("kind must be microblog, marketplace, short or video")?;
        if text.len() > MAX_TEXT {
            return Err(format!("text is longer than {MAX_TEXT} bytes"));
        }
        if text.trim().is_empty() && media.is_empty() {
            return Err("a post needs text or media".into());
        }
        if matches!(kind, Kind::Short | Kind::Video) && media.is_empty() {
            return Err("video posts need a media file".into());
        }
        let tags: Vec<String> = tags.iter().map(|t| t.trim().trim_start_matches('#').to_lowercase()).filter(|t| !t.is_empty()).collect();
        let p = Post {
            id: Uuid::new_v4(),
            owner,
            kind: kind.name().into(),
            topics: algo::topics_of(text, &tags),
            text: text.into(),
            media,
            tags,
            views: 0,
            created_at: unix_now(),
        };
        self.posts.insert(&p).map_err(|e| e.to_string())?;
        Ok(p)
    }

    /// Text -> Drive (`post-<id>.md`) -> post, in one go. Without a drive the text is only kept in the post.
    pub fn quick_post(&self, owner: Uuid, text: &str, tags: Vec<String>, drive: Option<&Drive>) -> Result<Post, String> {
        let mut media = vec![];
        if let Some(d) = drive {
            if text.trim().is_empty() {
                return Err("a post needs text".into());
            }
            let name = format!("post-{}.md", Uuid::new_v4());
            let meta = d.upload(&owner, &name, Some("text/markdown"), text.as_bytes(), None).map_err(|e| format!("saving to drive: {e}"))?;
            media.push(meta.id);
        }
        self.publish(owner, "microblog", text, media, tags)
    }

    pub fn profile(&self, user: &Uuid) -> Profile {
        self.profiles.get(user).ok().flatten().unwrap_or(Profile {
            id: *user,
            learned: Matrix::new(),
            provided: Matrix::new(),
            sway: 0.0,
            average_view: 0.0,
            views: 0,
        })
    }

    /// The user watched `post` for `seconds`: the post's view counter goes up, the user's average view
    /// time and learned matrix are updated (see [`algo`]).
    pub fn record_view(&self, user: &Uuid, post: &Uuid, seconds: f64) -> Result<Profile, String> {
        let p = self.posts.get(post).map_err(|e| e.to_string())?.ok_or("no such post")?;
        self.posts.update(post, |x| x.views += 1).map_err(|e| e.to_string())?;
        let mut prof = self.profile(user);
        prof.learned = algo::learn(&prof.learned, &p.topics, seconds, prof.average_view);
        let (avg, n) = algo::next_average(prof.average_view, prof.views, seconds);
        prof.average_view = avg;
        prof.views = n;
        self.profiles.insert(&prof).map_err(|e| e.to_string())?;
        Ok(prof)
    }

    /// Set the matrix and sway the user chose themselves.
    pub fn set_preferences(&self, user: &Uuid, provided: Matrix, sway: f64) -> Result<Profile, String> {
        if !(0.0..=1.0).contains(&sway) {
            return Err("sway must be between 0 and 1".into());
        }
        let mut prof = self.profile(user);
        prof.provided = provided;
        prof.sway = sway;
        self.profiles.insert(&prof).map_err(|e| e.to_string())?;
        Ok(prof)
    }

    /// Posts ranked for `user`: relevance first, newer first among equals. Without anything learned this is
    /// the plain newest-first timeline. The user's own posts are left out.
    pub fn feed(&self, user: &Uuid, limit: usize) -> Vec<Post> {
        let prof = self.profile(user);
        let used = algo::used_matrix(&prof.learned, &prof.provided, prof.sway);
        let mut v: Vec<(f64, Post)> = self.posts.find(|p| p.owner != *user).unwrap_or_default().into_iter().map(|p| (algo::score(&used, &p.topics), p)).collect();
        v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(b.1.created_at.cmp(&a.1.created_at)).then(a.1.id.cmp(&b.1.id)));
        v.into_iter().take(limit).map(|(_, p)| p).collect()
    }

    /// Posts whose text or tags contain `q`, newest first.
    pub fn search(&self, q: &str, limit: usize) -> Vec<Post> {
        let q = q.trim().trim_start_matches('#').to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let mut v = self.posts.find(|p| p.text.to_lowercase().contains(&q) || p.tags.iter().any(|t| *t == q)).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        v.truncate(limit);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sm() -> SocialMedia {
        SocialMedia::new(Database::memory().scope("s").unwrap()).unwrap()
    }

    #[test]
    fn publish_validates() {
        let s = sm();
        let me = Uuid::new_v4();
        assert!(s.publish(me, "nope", "x", vec![], vec![]).is_err());
        assert!(s.publish(me, "microblog", "  ", vec![], vec![]).is_err());
        assert!(s.publish(me, "video", "clip", vec![], vec![]).is_err());
        assert!(s.publish(me, "microblog", &"x".repeat(MAX_TEXT + 1), vec![], vec![]).is_err());
        let p = s.publish(me, "microblog", "hello #World", vec![], vec!["#Intro".into()]).unwrap();
        assert_eq!(p.tags, vec!["intro"]);
        assert!(p.topics.contains_key("world"));
        assert_eq!(s.search("#intro", 10).len(), 1);
        assert_eq!(s.search("HELLO", 10).len(), 1);
        assert!(s.search("", 10).is_empty());
    }

    #[test]
    fn viewing_teaches_the_feed() {
        let s = sm();
        let (author, me) = (Uuid::new_v4(), Uuid::new_v4());
        let rust = s.publish(author, "microblog", "#rust compilers and types", vec![], vec![]).unwrap();
        let cats = s.publish(author, "microblog", "#cats sleeping all day", vec![], vec![]).unwrap();
        s.posts.update(&cats.id, |p| p.created_at += 10).unwrap(); // newer
        assert_eq!(s.feed(&me, 10)[0].id, cats.id, "nothing learned: newest first");
        // first view sets the average, second longer view teaches
        s.record_view(&me, &cats.id, 10.0).unwrap();
        s.record_view(&me, &rust.id, 20.0).unwrap();
        let prof = s.profile(&me);
        assert_eq!(prof.views, 2);
        assert!(prof.learned["rust"] > 0.0);
        assert_eq!(s.feed(&me, 10)[0].id, rust.id, "liked rust more");
        // the user's own preference with full sway wins
        let mut pm = Matrix::new();
        pm.insert("cats".into(), 1.0);
        s.set_preferences(&me, pm, 1.0).unwrap();
        assert_eq!(s.feed(&me, 10)[0].id, cats.id);
        assert!(s.set_preferences(&me, Matrix::new(), 1.5).is_err());
        assert_eq!(s.posts.get(&rust.id).unwrap().unwrap().views, 1);
        assert!(s.record_view(&me, &Uuid::new_v4(), 1.0).is_err());
        assert!(s.feed(&author, 10).iter().all(|p| p.owner != author));
    }
}

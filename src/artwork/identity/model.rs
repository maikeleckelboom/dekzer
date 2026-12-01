//! The identity a playlist or collection carries, and the listener's
//! choices of it.
use crate::store::{PlaylistId, RootId};
use gpui_kit::{Hsla, assets::IconName, rgb};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Something in the library with an identity of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Subject {
    Playlist(PlaylistId),
    Collection(RootId),
}
impl Subject {
    /// The identity a subject has until the listener chooses another.
    pub fn default_identity(self) -> Identity {
        match self {
            Self::Playlist(_) => Identity::ReleaseCovers,
            Self::Collection(_) => Identity::Symbol {
                symbol: Symbol::Folder,
                tint: None,
            },
        }
    }
    /// The symbol shown when no artwork can be found.
    pub fn fallback(self) -> Symbol {
        match self {
            Self::Playlist(_) => Symbol::ListMusic,
            Self::Collection(_) => Symbol::Folder,
        }
    }
    pub fn noun(self) -> &'static str {
        match self {
            Self::Playlist(_) => "playlist",
            Self::Collection(_) => "collection",
        }
    }
}

macro_rules! symbols {
    ($($variant:ident: $icon:ident, $label:literal;)*) => {
        /// A drawn identity. Saved by name, so the order may change freely.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Symbol { $($variant),* }
        impl Symbol {
            pub const ALL: &[Self] = &[$(Self::$variant),*];
            pub fn icon(self) -> IconName {
                match self { $(Self::$variant => IconName::$icon),* }
            }
            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),* }
            }
        }
    };
}
symbols! {
    ListMusic: ListMusic, "Music List";
    Music: Music, "Notes";
    AudioLines: AudioLines, "Sound";
    Disc: Disc3, "Disc";
    Headphones: Headphones, "Headphones";
    Radio: Radio, "Radio";
    Mic: Mic, "Microphone";
    Guitar: Guitar, "Guitar";
    Piano: Piano, "Piano";
    Drum: Drum, "Drum";
    Heart: Heart, "Heart";
    Star: Star, "Star";
    Flame: Flame, "Flame";
    Zap: Zap, "Lightning";
    Sparkles: Sparkles, "Sparkles";
    Moon: Moon, "Moon";
    Sun: Sun, "Sun";
    Coffee: Coffee, "Coffee";
    Car: Car, "Car";
    Dumbbell: Dumbbell, "Workout";
    Party: PartyPopper, "Party";
    Leaf: Leaf, "Leaf";
    Snowflake: Snowflake, "Snowflake";
    Mountain: Mountain, "Mountain";
    Rocket: Rocket, "Rocket";
    Gem: Gem, "Gem";
    Skull: Skull, "Skull";
    Folder: Folder, "Folder";
}

/// A symbol's color. Muted to sit on graphite next to real artwork.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    Red,
    Orange,
    Amber,
    Green,
    Teal,
    Blue,
    Violet,
    Pink,
}
impl Tint {
    pub const ALL: &[Self] = &[
        Self::Red,
        Self::Orange,
        Self::Amber,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Violet,
        Self::Pink,
    ];
    pub fn color(self) -> Hsla {
        rgb(match self {
            Self::Red => 0xe07a70,
            Self::Orange => 0xe0955e,
            Self::Amber => 0xd8b25a,
            Self::Green => 0x83bd8c,
            Self::Teal => 0x65b8b0,
            Self::Blue => 0x7fa8db,
            Self::Violet => 0xa894dc,
            Self::Pink => 0xd888b4,
        })
        .into()
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Teal => "Teal",
            Self::Blue => "Blue",
            Self::Violet => "Violet",
            Self::Pink => "Pink",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Identity {
    /// Covers of the subject's own releases.
    #[serde(rename = "artwork")]
    ReleaseCovers,
    Symbol {
        symbol: Symbol,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<Tint>,
    },
    /// An image the listener chose: an authored image, by its name in the
    /// identity store's image folder.
    Image { file: String },
}
impl Identity {
    /// The authored image this identity uses, if any.
    pub fn image(&self) -> Option<&str> {
        match self {
            Self::Image { file } => Some(file),
            _ => None,
        }
    }
}

/// The identities the listener chose. Defaults are never recorded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub playlists: BTreeMap<PlaylistId, Identity>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub collections: BTreeMap<RootId, Identity>,
}
impl Choices {
    pub fn get(&self, subject: Subject) -> Option<&Identity> {
        match subject {
            Subject::Playlist(id) => self.playlists.get(&id),
            Subject::Collection(id) => self.collections.get(&id),
        }
    }
    /// Records `identity`, or forgets the subject's choice when it is the
    /// default. Returns the identity it replaces.
    pub fn set(&mut self, subject: Subject, identity: Option<Identity>) -> Option<Identity> {
        let identity = identity.filter(|i| *i != subject.default_identity());
        match (subject, identity) {
            (Subject::Playlist(id), Some(i)) => self.playlists.insert(id, i),
            (Subject::Playlist(id), None) => self.playlists.remove(&id),
            (Subject::Collection(id), Some(i)) => self.collections.insert(id, i),
            (Subject::Collection(id), None) => self.collections.remove(&id),
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (Subject, &Identity)> {
        self.playlists
            .iter()
            .map(|(id, i)| (Subject::Playlist(*id), i))
            .chain(
                self.collections
                    .iter()
                    .map(|(id, i)| (Subject::Collection(*id), i)),
            )
    }
    pub fn is_empty(&self) -> bool {
        self.playlists.is_empty() && self.collections.is_empty()
    }
    pub fn image_names(&self) -> std::collections::HashSet<&str> {
        self.iter()
            .filter_map(|(_, identity)| identity.image())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Choices, Identity, Subject, Symbol, Tint};

    #[test]
    fn only_chosen_identities_are_recorded_and_defaults_are_forgotten() {
        let mut choices = Choices::default();
        let red_star = Identity::Symbol {
            symbol: Symbol::Star,
            tint: Some(Tint::Red),
        };
        assert!(
            choices
                .set(Subject::Playlist(4), Some(red_star.clone()))
                .is_none()
        );
        // Choosing the default removes the entry.
        choices.set(Subject::Playlist(5), Some(Identity::ReleaseCovers));
        choices.set(
            Subject::Collection(2),
            Some(Identity::Symbol {
                symbol: Symbol::Folder,
                tint: None,
            }),
        );
        choices.set(
            Subject::Collection(3),
            Some(Identity::Image {
                file: "0123456789abcdef.png".into(),
            }),
        );
        choices.set(Subject::Collection(5), Some(Identity::ReleaseCovers));
        let json = serde_json::to_value(&choices).unwrap();
        let expected: serde_json::Value = serde_json::from_str(
            r#"{
                "playlists": {"4": {"kind": "symbol", "symbol": "star", "tint": "red"}},
                "collections": {
                    "3": {"kind": "image", "file": "0123456789abcdef.png"},
                    "5": {"kind": "artwork"}
                }
            }"#,
        )
        .unwrap();
        assert_eq!(json, expected);
        let restored: Choices = serde_json::from_value(json).unwrap();
        assert_eq!(restored, choices);
        assert!(choices.image_names().contains("0123456789abcdef.png"));
        assert_eq!(
            choices.set(Subject::Playlist(4), None),
            Some(red_star),
            "reset returns the replaced choice"
        );
    }
}

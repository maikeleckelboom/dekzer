//! The identity a playlist or collection carries, and the listener's
//! choices of it. [`store`] keeps the choices and the images the listener
//! authored.
use crate::store::{PlaylistId, RootId, Subject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod store;

/// The identity a subject has until the listener chooses another.
pub fn default_identity(subject: Subject) -> Identity {
    match subject {
        Subject::Playlist(_) => Identity::ReleaseCovers,
        Subject::Collection(_) => Identity::Symbol {
            symbol: Symbol::Folder,
            tint: None,
        },
    }
}

/// The symbol shown when no artwork can be found.
pub fn fallback_symbol(subject: Subject) -> Symbol {
    match subject {
        Subject::Playlist(_) => Symbol::ListMusic,
        Subject::Collection(_) => Symbol::Folder,
    }
}

macro_rules! symbols {
    ($($variant:ident: $label:literal;)*) => {
        /// A drawn identity. Saved by name, so the order may change freely.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Symbol { $($variant),* }
        impl Symbol {
            pub const ALL: &[Self] = &[$(Self::$variant),*];
            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),* }
            }
        }
    };
}
symbols! {
    ListMusic: "Music List";
    Music: "Notes";
    AudioLines: "Sound";
    Disc: "Disc";
    Headphones: "Headphones";
    Radio: "Radio";
    Mic: "Microphone";
    Guitar: "Guitar";
    Piano: "Piano";
    Drum: "Drum";
    Heart: "Heart";
    Star: "Star";
    Flame: "Flame";
    Zap: "Lightning";
    Sparkles: "Sparkles";
    Moon: "Moon";
    Sun: "Sun";
    Coffee: "Coffee";
    Car: "Car";
    Dumbbell: "Workout";
    Party: "Party";
    Leaf: "Leaf";
    Snowflake: "Snowflake";
    Mountain: "Mountain";
    Rocket: "Rocket";
    Gem: "Gem";
    Skull: "Skull";
    Folder: "Folder";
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
        let identity = identity.filter(|i| *i != default_identity(subject));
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

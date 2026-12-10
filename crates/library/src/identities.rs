//! The visual identity a playlist or collection carries (release covers, a
//! symbol or an authored image) and the listener's choices of it. [`store`]
//! keeps the choices and the images the listener authored.
use crate::store::{PlaylistId, RootId, Subject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod store;

/// The visual identity a subject has until the listener chooses another.
pub fn default_identity(subject: Subject) -> VisualIdentity {
    match subject {
        Subject::Playlist(_) => VisualIdentity::ReleaseCovers,
        Subject::Collection(_) => VisualIdentity::Symbol {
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
pub enum VisualIdentity {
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
impl VisualIdentity {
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
    pub playlists: BTreeMap<PlaylistId, VisualIdentity>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub collections: BTreeMap<RootId, VisualIdentity>,
}
impl Choices {
    pub fn get(&self, subject: Subject) -> Option<&VisualIdentity> {
        match subject {
            Subject::Playlist(id) => self.playlists.get(&id),
            Subject::Collection(id) => self.collections.get(&id),
        }
    }
    /// Records `identity`, or forgets the subject's choice when it is the
    /// default. Returns the identity it replaces.
    pub fn set(
        &mut self,
        subject: Subject,
        identity: Option<VisualIdentity>,
    ) -> Option<VisualIdentity> {
        let identity = identity.filter(|i| *i != default_identity(subject));
        match (subject, identity) {
            (Subject::Playlist(id), Some(i)) => self.playlists.insert(id, i),
            (Subject::Playlist(id), None) => self.playlists.remove(&id),
            (Subject::Collection(id), Some(i)) => self.collections.insert(id, i),
            (Subject::Collection(id), None) => self.collections.remove(&id),
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (Subject, &VisualIdentity)> {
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
    use super::{Choices, Subject, Symbol, Tint, VisualIdentity};

    #[test]
    fn only_chosen_identities_are_recorded_and_defaults_are_forgotten() {
        let mut choices = Choices::default();
        let red_star = VisualIdentity::Symbol {
            symbol: Symbol::Star,
            tint: Some(Tint::Red),
        };
        assert!(
            choices
                .set(Subject::Playlist(4), Some(red_star.clone()))
                .is_none()
        );
        // Choosing the default removes the entry.
        choices.set(Subject::Playlist(5), Some(VisualIdentity::ReleaseCovers));
        choices.set(
            Subject::Collection(2),
            Some(VisualIdentity::Symbol {
                symbol: Symbol::Folder,
                tint: None,
            }),
        );
        choices.set(
            Subject::Collection(3),
            Some(VisualIdentity::Image {
                file: "0123456789abcdef.png".into(),
            }),
        );
        choices.set(Subject::Collection(5), Some(VisualIdentity::ReleaseCovers));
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

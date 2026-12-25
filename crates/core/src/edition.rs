//! Which RE-KORD this hub belongs to.

use crate::layout::PreferredLayout;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Edition {
    /// A hub for a household: accounts, admin panel, downloads, remote access.
    #[default]
    Full,
    /// RE-KORD LITE: the hub inside the phone app, for that app alone.
    Lite,
}

impl Edition {
    /// `edition` of the health answer. The full hub says nothing: hubs up to 5.4
    /// do not either.
    pub fn health_name(self) -> Option<&'static str> {
        match self {
            Edition::Full => None,
            Edition::Lite => Some("lite"),
        }
    }

    pub fn is_lite(self) -> bool {
        self == Edition::Lite
    }

    /// How a music folder without a `.kord/library-layout.json` is read. The music
    /// of a phone comes from many hands, in no particular folders.
    pub fn default_layout(self) -> PreferredLayout {
        match self {
            Edition::Full => PreferredLayout::ArtistAlbumTrack,
            Edition::Lite => PreferredLayout::Tags,
        }
    }
}

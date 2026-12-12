//! Stream Deck status and setup actions shared by Updates and Settings.

use crate::streamdeck::{self, StreamDeckFile};

use super::AppCore;

impl AppCore {
    /// Look at Stream Deck again. Called when the **Updates** or **Settings** page opens and
    /// when a WebSocket client connects or leaves: Stream Deck starts the plugin right after an
    /// install or upgrade, and the plugin connects.
    pub fn refresh_stream_deck(&self) {
        let status = streamdeck::detect();
        let changed = match self.state.write() {
            Ok(mut g) => {
                let changed = g.stream_deck != status;
                g.stream_deck = status;
                changed
            }
            Err(_) => false,
        };
        if changed {
            self.emit_state_changed();
        }
    }

    pub fn open_stream_deck_file(&self, file: StreamDeckFile) -> Result<(), String> {
        file.open()
    }
}

use serde::{Deserialize, Serialize};
use std::{
    fs,
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub title: String,
    pub url: String,
    pub visited_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct BrowserStore {
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    #[serde(skip)]
    file_path: PathBuf,
}

impl BrowserStore {
    pub fn load(data_dir: &Path) -> Self {
        let file_path = data_dir.join("aero-data.json");
        let mut store = fs::read(&file_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .unwrap_or_default();

        store.file_path = file_path;
        store
    }

    pub fn add_visit(&mut self, title: String, url: String) {
        let visited_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();

        self.history.insert(
            0,
            HistoryEntry {
                title,
                url,
                visited_at,
            },
        );
        self.history.truncate(500);
        let _ = self.save();
    }

    pub fn add_bookmark(&mut self, title: String, url: String) {
        if self.bookmarks.iter().any(|bookmark| bookmark.url == url) {
            return;
        }

        self.bookmarks.push(Bookmark { title, url });
        let _ = self.save();
    }

    pub fn remove_bookmark(&mut self, url: &str) {
        self.bookmarks.retain(|bookmark| bookmark.url != url);
        let _ = self.save();
    }

    fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let bytes = serde_json::to_vec_pretty(self)
            .map_err(io::Error::other)?;
        let temporary_path = self.file_path.with_extension("json.tmp");
        fs::write(&temporary_path, bytes)?;
        fs::rename(temporary_path, &self.file_path)
    }
}

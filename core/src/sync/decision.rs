//! What a sync does with one path: a port of the Android app's `SyncDecision`. Pure, so that the
//! whole table is tested.

/// How the local copy differs from what was last agreed with the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local {
    Clean,
    Modified,
    New,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// The server has content we do not.
    Download,
    /// Gone on the server, and nothing changed here.
    DeleteLocal,
    /// Gone on both sides: only to be forgotten.
    Forget,
    /// `if_match` guards against overwriting a change on the server, `if_none_match` against
    /// overwriting something new there.
    Upload {
        if_match: Option<String>,
        if_none_match: bool,
    },
    /// Changed on both sides: both versions are kept.
    Conflict,
    DeleteRemote {
        if_match: Option<String>,
    },
    /// Deleted here but changed on the server meanwhile: the server's version comes back.
    KeepRemote,
    /// Renamed or moved here and untouched on the server.
    MoveRemote {
        from: String,
    },
}

/// The decision for one file. `base`: the ETag last agreed with the server; `remote`: the one it
/// reports now, `None` when the file isn't there; `moved_from`: where a new file was before.
pub fn decide(local: Option<Local>, base: Option<&str>, remote: Option<&str>, moved_from: Option<&str>) -> Action {
    let changed = remote != base;
    let owned = |s: Option<&str>| s.map(str::to_string);
    match local {
        None if remote.is_some() => Action::Download,
        None => Action::None,
        Some(Local::Clean) => match remote {
            None => Action::DeleteLocal,
            Some(_) if changed => Action::Download,
            Some(_) => Action::None,
        },
        Some(Local::Modified) => match remote {
            None => Action::Upload { if_match: None, if_none_match: true },
            Some(_) if changed => Action::Conflict,
            Some(_) => Action::Upload { if_match: owned(base), if_none_match: false },
        },
        Some(Local::New) => match (remote, moved_from) {
            (Some(_), _) => Action::Conflict,
            (None, Some(from)) => Action::MoveRemote { from: from.to_string() },
            (None, None) => Action::Upload { if_match: None, if_none_match: true },
        },
        Some(Local::Deleted) => match remote {
            None => Action::Forget,
            Some(_) if changed => Action::KeepRemote,
            Some(_) => Action::DeleteRemote { if_match: owned(base) },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Option<&str> = Some("e1");
    const CHANGED: Option<&str> = Some("e2");

    fn upload(if_match: Option<&str>, if_none_match: bool) -> Action {
        Action::Upload { if_match: if_match.map(str::to_string), if_none_match }
    }

    #[test]
    fn unknown_remote_file_is_downloaded() {
        assert_eq!(decide(None, None, CHANGED, None), Action::Download);
        assert_eq!(decide(None, None, None, None), Action::None);
    }

    #[test]
    fn clean_files() {
        assert_eq!(decide(Some(Local::Clean), BASE, BASE, None), Action::None);
        assert_eq!(decide(Some(Local::Clean), BASE, CHANGED, None), Action::Download);
        assert_eq!(decide(Some(Local::Clean), BASE, None, None), Action::DeleteLocal);
    }

    #[test]
    fn modified_files() {
        assert_eq!(decide(Some(Local::Modified), BASE, BASE, None), upload(BASE, false));
        assert_eq!(decide(Some(Local::Modified), BASE, CHANGED, None), Action::Conflict);
        assert_eq!(decide(Some(Local::Modified), BASE, None, None), upload(None, true));
    }

    #[test]
    fn new_files() {
        assert_eq!(decide(Some(Local::New), None, None, None), upload(None, true));
        assert_eq!(decide(Some(Local::New), None, CHANGED, None), Action::Conflict);
        let from = Some("old.md");
        assert_eq!(decide(Some(Local::New), None, None, from), Action::MoveRemote { from: "old.md".into() });
        assert_eq!(decide(Some(Local::New), None, CHANGED, from), Action::Conflict);
    }

    #[test]
    fn deleted_files() {
        let delete = Action::DeleteRemote { if_match: Some("e1".into()) };
        assert_eq!(decide(Some(Local::Deleted), BASE, BASE, None), delete);
        assert_eq!(decide(Some(Local::Deleted), BASE, CHANGED, None), Action::KeepRemote);
        assert_eq!(decide(Some(Local::Deleted), BASE, None, None), Action::Forget);
    }
}

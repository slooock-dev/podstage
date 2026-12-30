//! The head container of this instance: its one `podman ps -a` row.

use super::{ASK_TIMEOUT, HEAD_LABEL, INSTANCE_LABEL, PsJson, answer, decode_list, is_live};
use crate::error::Result;
use crate::run::{Cmd, Ctx};

/// The head container of this instance as `podman ps -a` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadRow {
    pub id: String,
    /// podman's state, lowercased.
    pub state: String,
    /// The image it was made from, without a `sha256:` prefix, lowercased;
    /// empty when podman names none.
    pub image_id: String,
}

impl HeadRow {
    /// As [`super::PsRow::live`].
    pub fn live(&self) -> bool {
        is_live(&self.state)
    }
}

/// This instance's head container, of any state: the row of `podman ps -a
/// --filter label=io.podstage.head --format json` with the head's name
/// (`Paths::head_container`) and this instance's label. None when there is
/// none. `Code::NoAnswer` when podman is silent, `Code::NotFound` without
/// podman.
pub fn head(ctx: &Ctx) -> Result<Option<HeadRow>> {
    let filter = format!("label={HEAD_LABEL}");
    let cmd = Cmd::new("podman")
        .args(["ps", "-a", "--filter", &filter, "--format", "json"])
        .timeout(ASK_TIMEOUT);
    let rows: Vec<PsJson> = decode_list(&cmd, &answer(ctx, &cmd)?)?;
    let name = ctx.paths.head_container();
    let found = rows.into_iter().find(|row| {
        let labels = row.labels.as_ref();
        let instance = labels
            .and_then(|l| l.get(INSTANCE_LABEL))
            .map_or("", String::as_str);
        let named = row.names.as_ref().is_some_and(|n| n.contains(&name));
        named
            && labels.is_some_and(|l| l.contains_key(HEAD_LABEL))
            && instance == ctx.paths.instance
    });
    Ok(found.map(|row| HeadRow {
        image_id: row
            .image_id
            .as_deref()
            .unwrap_or("")
            .trim_start_matches("sha256:")
            .to_ascii_lowercase(),
        state: row.state.trim().to_ascii_lowercase(),
        id: row.id,
    }))
}

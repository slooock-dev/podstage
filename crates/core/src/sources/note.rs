//! The sentences of rows and batch outcomes as catalog key and parameters: a reader words them in its language and parses no English.

use std::collections::BTreeMap;

use podstage_proto::api::Note;

use crate::i18n::fill;

/// The sentence of `key` (marked `tr_key!`) with its placeholder values.
pub(crate) fn note(key: &str, params: &[(&str, &str)]) -> Note {
    Note {
        key: key.to_owned(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        nested: BTreeMap::new(),
    }
}

/// The sentence of `key` without placeholders.
pub(crate) fn plain(key: &str) -> Note {
    note(key, &[])
}

/// `outer` with `inner` in its placeholder `name`.
pub(crate) fn within(mut outer: Note, name: &str, inner: Note) -> Note {
    outer.nested.insert(name.to_owned(), inner);
    outer
}

/// The English sentence of `n`, for the fields a reader shows as they are.
pub(crate) fn english(n: &Note) -> String {
    let nested: Vec<(&str, String)> = n
        .nested
        .iter()
        .map(|(k, v)| (k.as_str(), english(v)))
        .collect();
    let args: Vec<(&str, &str)> = n
        .params
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .chain(nested.iter().map(|(k, v)| (*k, v.as_str())))
        .collect();
    fill(&n.key, &args)
}

/// The English sentences of `notes`, joined by "; ".
pub(crate) fn joined(notes: &[Note]) -> String {
    notes.iter().map(english).collect::<Vec<_>>().join("; ")
}

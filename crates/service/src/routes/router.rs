//! The router, built from the proto route table.
//!
//! Path patterns come from `podstage_proto::api::ROUTES` only; no path is
//! typed a second time here. A capture matches `[A-Za-z0-9._-]{1,64}`,
//! never `.` or `..`, and is never percent-decoded, so a capture value
//! holds no separator and names no parent: it is safe as a lookup key and
//! never reaches a path join as a path. An encoded slash or dot matches
//! no capture and the request is `not_found`.

use std::collections::BTreeMap;

use podstage_core::error::{Error, Result};
use podstage_proto::Code;
use podstage_proto::api::{Method, Route};

use super::Handler;
use crate::static_files::walk;

/// `(name, value)` per capture of a pattern, in path order.
pub type Captures = Vec<(&'static str, String)>;

/// One path segment of a pattern.
#[derive(Debug, Clone, Copy)]
enum Segment {
    Literal(&'static str),
    Capture(&'static str),
}

struct Entry {
    route: Route,
    segments: Vec<Segment>,
    handler: Handler,
}

/// What a path and method lead to.
pub enum Found<'a> {
    Route {
        route: &'a Route,
        handler: Handler,
        captures: Captures,
    },
    /// The path is known, the method is not: the methods it takes.
    Method(Vec<&'static str>),
    None,
}

pub struct Router {
    entries: Vec<Entry>,
}

impl Router {
    /// The router of `routes` with `handlers` by route id. Fails on two
    /// routes of one method that one request path matches and that have
    /// as many literal segments (equal patterns included: captures are
    /// compared by place, not name), on a handler id given twice, on a
    /// handler id no route has and on a route without a handler. Each would
    /// leave a route or a handler unreachable, silently; of two overlapping
    /// patterns with different literal counts the one with more literals
    /// answers ([`Router::find`]).
    pub fn build(routes: &[Route], handlers: &[(&str, Handler)]) -> Result<Router> {
        let mut by_id: BTreeMap<&str, Handler> = BTreeMap::new();
        for (id, handler) in handlers {
            if by_id.insert(id, *handler).is_some() {
                return Err(Error::new(
                    Code::Internal,
                    format!("two handlers for route {id}"),
                ));
            }
        }
        let mut staged: Vec<(Route, Vec<Segment>, Option<Handler>)> =
            Vec::with_capacity(routes.len());
        for route in routes {
            let segments = segments(route.path);
            for (other, others, _) in &staged {
                if other.method == route.method
                    && overlap(others, &segments)
                    && literals(others) == literals(&segments)
                {
                    return Err(Error::new(
                        Code::Internal,
                        format!(
                            "{} {} ({}) and {} ({}) match one request",
                            route.method.as_str(),
                            other.path,
                            other.id,
                            route.path,
                            route.id
                        ),
                    ));
                }
            }
            staged.push((*route, segments, by_id.remove(route.id)));
        }
        if let Some(id) = by_id.keys().next() {
            return Err(Error::new(
                Code::Internal,
                format!("a handler for {id}, which is no route"),
            ));
        }
        let entries = staged
            .into_iter()
            .map(|(route, segments, handler)| {
                let handler = handler.ok_or_else(|| {
                    Error::new(Code::Internal, format!("route {} has no handler", route.id))
                })?;
                Ok(Entry {
                    route,
                    segments,
                    handler,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Router { entries })
    }

    /// The route for `method` and the raw (not decoded) `path`. Of two
    /// patterns that match, the one with more literal segments wins: a
    /// reserved name beats an id capture.
    pub fn find(&self, method: &str, path: &str) -> Found<'_> {
        let parts: Vec<&str> = path.split('/').collect();
        let mut best: Option<(&Entry, usize, Captures)> = None;
        let mut allow: Vec<&'static str> = Vec::new();
        for entry in &self.entries {
            let Some(captures) = matches(&entry.segments, &parts) else {
                continue;
            };
            if entry.route.method.as_str() != method {
                if !allow.contains(&entry.route.method.as_str()) {
                    allow.push(entry.route.method.as_str());
                }
                continue;
            }
            let literals = entry.segments.len() - captures.len();
            if best.as_ref().is_none_or(|(_, n, _)| literals > *n) {
                best = Some((entry, literals, captures));
            }
        }
        match best {
            Some((entry, _, captures)) => Found::Route {
                route: &entry.route,
                handler: entry.handler,
                captures,
            },
            None if !allow.is_empty() => {
                allow.sort_by_key(|m| method_order(m));
                Found::Method(allow)
            }
            None => Found::None,
        }
    }

    /// The route `id` and its handler, for a call in process; None for an
    /// id the table does not have.
    pub fn by_id(&self, id: &str) -> Option<(&Route, Handler)> {
        self.entries
            .iter()
            .find(|e| e.route.id == id)
            .map(|e| (&e.route, e.handler))
    }
}

fn segments(path: &'static str) -> Vec<Segment> {
    path.split('/')
        .map(
            |s| match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                Some(name) => Segment::Capture(name),
                None => Segment::Literal(s),
            },
        )
        .collect()
}

fn literals(segments: &[Segment]) -> usize {
    segments
        .iter()
        .filter(|s| matches!(s, Segment::Literal(_)))
        .count()
}

/// True when one request path matches both patterns.
fn overlap(a: &[Segment], b: &[Segment]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Segment::Literal(x), Segment::Literal(y)) => x == y,
            (Segment::Literal(l), Segment::Capture(_))
            | (Segment::Capture(_), Segment::Literal(l)) => walk::capturable(l),
            (Segment::Capture(_), Segment::Capture(_)) => true,
        })
}

fn matches(segments: &[Segment], parts: &[&str]) -> Option<Captures> {
    if segments.len() != parts.len() {
        return None;
    }
    let mut captures = Vec::new();
    for (segment, part) in segments.iter().zip(parts) {
        match segment {
            Segment::Literal(l) if l == part => {}
            Segment::Literal(_) => return None,
            Segment::Capture(name) if walk::capturable(part) => {
                captures.push((*name, (*part).to_owned()));
            }
            Segment::Capture(_) => return None,
        }
    }
    Some(captures)
}

fn method_order(m: &str) -> usize {
    [Method::Get, Method::Post, Method::Patch, Method::Delete]
        .iter()
        .position(|x| x.as_str() == m)
        .unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes;

    #[test]
    fn test_literal_beats_capture() {
        let router = routes::table().map_err(|e| e.detail).unwrap();
        let Found::Route { route, .. } = router.find("GET", "/api/v1/sandboxes/adoptable") else {
            panic!("no route");
        };
        assert_eq!(route.id, "sandboxes.adoptable");
    }

    /// Each area file lists its own routes only, the areas in name order.
    /// That every route of the contract has a handler, and so its area a
    /// file, is `Router::build`'s refusal, which `routes::table()` meets.
    #[test]
    fn test_each_area_registers_its_own_routes() {
        let all = routes::handlers();
        assert!(all.iter().any(|(id, _)| *id == "open.hello"));
        for &(area, table) in routes::AREAS {
            for (id, _) in table {
                assert!(id.starts_with(&format!("{area}.")), "{area}: {id}");
            }
        }
        let names: Vec<&str> = routes::AREAS.iter().map(|(a, _)| *a).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }
}

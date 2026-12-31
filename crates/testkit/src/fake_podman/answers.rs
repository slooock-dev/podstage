//! The answers of the fake `podman` subcommands.

use super::*;

/// Fails the test as an undeclared call: recorded for the drop check of the
/// world, then raised.
pub(super) fn reject(state: &Mutex<State>, cmd: &Cmd, why: &str) -> ! {
    lock(state)
        .undeclared
        .push(format!("{} ({why})", cmd.display()));
    crate::fail(format!(
        "undeclared call (podman preset, {why}): {}",
        cmd.display()
    ))
}

type Answer = Result<Outcome, String>;

pub(super) fn ok(out: impl Into<String>) -> Answer {
    Ok(Outcome::Ran {
        status: 0,
        out: out.into(),
        err: String::new(),
        truncated: false,
    })
}

pub(super) fn refuse(status: i32, err: impl Into<String>) -> Answer {
    Ok(Outcome::Ran {
        status,
        out: String::new(),
        err: format!("Error: {}\n", err.into()),
        truncated: false,
    })
}

pub(super) fn labels_json(labels: &[(String, String)]) -> Value {
    if labels.is_empty() {
        return Value::Null;
    }
    Value::Object(labels.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
}

/// Whether two image ids name one image, as the core's `same_image`:
/// `sha256:` dropped, case ignored, equal or one a prefix (12 or more
/// characters) of the other.
pub(super) fn same_image(a: &str, b: &str) -> bool {
    let a = a.trim_start_matches("sha256:").to_ascii_lowercase();
    let b = b.trim_start_matches("sha256:").to_ascii_lowercase();
    let prefix = |short: &str, of: &str| short.len() >= 12 && of.starts_with(short);
    a == b || prefix(&a, &b) || prefix(&b, &a)
}

pub(super) fn find_container(t: &Table, key: &str) -> Option<usize> {
    t.containers
        .iter()
        .position(|c| c.name == key || c.id == key)
}

/// An image by its tag or its whole id.
pub(super) fn find_image(t: &Table, key: &str) -> Option<usize> {
    t.images
        .iter()
        .position(|i| i.id == key || i.names.iter().any(|n| n == key))
}

pub(super) fn ps(t: &mut Table, args: &[String]) -> Answer {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let keep: Box<dyn Fn(&ContainerRow) -> bool> = match args.as_slice() {
        ["ps", "-a", "--format", "json"] => Box::new(|_| true),
        ["ps", "-a", "--filter", f, "--format", "json"] => match f.strip_prefix("label=") {
            Some(key) if key == HEAD_LABEL => {
                Box::new(|c: &ContainerRow| c.labels.iter().any(|(k, _)| k == HEAD_LABEL))
            }
            _ => return Err("`ps` filters by the head label only".into()),
        },
        ["ps", "-a", "--filter", a, "--filter", b, "--format", "json"]
            if (*a, *b) == (SESSION_NAMES, OLD_NAME) =>
        {
            // podman ORs the values of one key and reads a name filter as
            // a regular expression: here a prefix and an exact name.
            let prefix = SESSION_NAMES.trim_start_matches("name=^").to_owned();
            Box::new(move |c: &ContainerRow| c.name.starts_with(&prefix) || c.name == OLD_CONTAINER)
        }
        _ => {
            return Err(format!(
                "`ps` is sent as `-a [--filter label={HEAD_LABEL} | --filter {SESSION_NAMES} \
                 --filter {OLD_NAME}] --format json`"
            ));
        }
    };
    let rows: Vec<Value> = t
        .containers
        .iter()
        .filter(|c| keep(c))
        .map(|c| {
            json!({
                "Id": c.id,
                "Names": [c.name],
                "State": c.state,
                "Labels": labels_json(&c.labels),
                "ImageID": c.image_id,
            })
        })
        .collect();
    ok(Value::Array(rows).to_string())
}

pub(super) fn container_inspect(t: &mut Table, args: &[String]) -> Answer {
    let [c, i, f, template, name] = args else {
        return Err("`container inspect` takes a format and one container".into());
    };
    if (c.as_str(), i.as_str(), f.as_str()) != ("container", "inspect", "--format") {
        return Err("`container inspect` takes a format and one container".into());
    }
    let pick: fn(&ContainerRow) -> String = match template.as_str() {
        "{{.State.Status}}" => |c: &ContainerRow| c.state.clone(),
        "{{.State.Pid}}" => |c: &ContainerRow| c.pid.to_string(),
        r#"{{.State.Status}} {{.State.Pid}} {{index .Config.Labels "io.podstage.lan"}}"# => {
            |c: &ContainerRow| {
                let label = c.labels.iter().find(|(k, _)| k == LAN_LABEL);
                let label = label.map_or("", |(_, v)| v.as_str());
                format!("{} {} {label}", c.state, c.pid)
            }
        }
        _ => {
            return Err(
                "only the formats of calls::inspect, calls::init_pid and calls::switch are answered"
                    .into(),
            );
        }
    };
    match find_container(t, name) {
        Some(n) => ok(format!("{}\n", pick(&t.containers[n]))),
        None => refuse(125, format!("no such container {name}")),
    }
}

pub(super) fn stop(t: &mut Table, args: &[String]) -> Answer {
    let [s, flag, secs, sep, name] = args else {
        return Err("`stop` takes `-t <n> -- <container>`".into());
    };
    if s != "stop" || flag != "-t" || sep != "--" || secs.parse::<u32>().is_err() {
        return Err("`stop` takes `-t <n> -- <container>`".into());
    }
    let Some(n) = find_container(t, name) else {
        return refuse(
            125,
            format!("no container with name or ID \"{name}\" found: no such container"),
        );
    };
    let c = &mut t.containers[n];
    if STOPPABLE.contains(&c.state.as_str()) {
        c.state = "exited".into();
    }
    ok(format!("{}\n", c.name))
}

pub(super) fn rm(t: &mut Table, args: &[String]) -> Answer {
    if let ["rm", "-f", "-t", "0", "--", name] =
        args.iter().map(String::as_str).collect::<Vec<_>>()[..]
    {
        // podman's `-f` takes a missing container as removed.
        let named = |c: &ContainerRow| c.name == name || c.id == name;
        let Some(n) = t.containers.iter().position(named) else {
            return ok("");
        };
        if !t.containers[n].labels.iter().any(|(k, _)| k == LAN_LABEL) {
            return Err(format!(
                "{name} is not the LAN switch: never removed by force"
            ));
        }
        t.containers.remove(n);
        return ok(format!("{name}\n"));
    }
    let [r, sep, id] = args else {
        return Err("`rm` takes `-- <container id>`, a flag only for the LAN switch".into());
    };
    if r != "rm" || sep != "--" {
        return Err("`rm` takes `-- <container id>`, a flag only for the LAN switch".into());
    }
    let Some(n) = t.containers.iter().position(|c| c.id == *id) else {
        return refuse(
            1,
            format!("no container with ID or name \"{id}\" found: no such container"),
        );
    };
    let c = &t.containers[n];
    if !REMOVABLE.contains(&c.state.as_str()) {
        return refuse(
            2,
            format!(
                "cannot remove container {} as it is {} - running or paused containers cannot be removed without force: container state improper",
                c.id, c.state
            ),
        );
    }
    let id = t.containers.remove(n).id;
    ok(format!("{id}\n"))
}

pub(super) fn images(t: &mut Table, args: &[String]) -> Answer {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (dangling, label) = match args.as_slice() {
        [
            "images",
            "--filter",
            "dangling=true",
            "--filter",
            label,
            "--format",
            "json",
        ] => (true, *label),
        ["images", "--filter", label, "--format", "json"] => (false, *label),
        _ => {
            return Err(
                "`images` is sent as `[--filter dangling=true] --filter label=<key>[=<v>] --format json`"
                    .into(),
            );
        }
    };
    let Some(filter) = label.strip_prefix("label=") else {
        return Err(format!("filter {label:?} is no label filter"));
    };
    let (key, want) = match filter.split_once('=') {
        Some((key, value)) => (key, Some(value)),
        None => (filter, None),
    };
    if dangling && (key != IMAGE_LABEL || want.is_none()) {
        // The label key is the one the core sends.
        return Err(format!(
            "filter {label:?} is not label={IMAGE_LABEL}=<image>"
        ));
    }
    let rows: Vec<Value> = t
        .images
        .iter()
        .filter(|i| !dangling || i.names.is_empty())
        .filter(|i| {
            i.labels
                .iter()
                .any(|(k, v)| k == key && want.is_none_or(|w| v == w))
        })
        .map(|i| {
            let names = if i.names.is_empty() {
                Value::Null
            } else {
                json!(i.names)
            };
            json!({
                "Id": i.id,
                "Names": names,
                "Labels": labels_json(&i.labels),
                "Size": i.size,
                "VirtualSize": i.size,
            })
        })
        .collect();
    ok(Value::Array(rows).to_string())
}

pub(super) fn image(t: &mut Table, args: &[String]) -> Answer {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["image", "exists", name] => match find_image(t, name) {
            Some(_) => ok(""),
            None => Ok(Outcome::Ran {
                status: 1,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }),
        },
        ["image", "inspect", "--format", "json", name] => match find_image(t, name) {
            Some(n) => {
                let i = &t.images[n];
                let labels = labels_json(&i.labels);
                ok(json!([{
                    "Id": i.id,
                    "Config": { "Labels": labels },
                    "Labels": labels,
                }])
                .to_string())
            }
            None => refuse(125, format!("{name}: image not known")),
        },
        ["image", "rm", "--", key] => {
            let Some(n) = find_image(t, key) else {
                return refuse(1, format!("{key}: image not known"));
            };
            let by_id = t.images[n].id == *key;
            let current = t.images[n].labels.iter().any(|(k, _)| k == IMAGE_LABEL);
            if by_id && !t.images[n].names.is_empty() && current {
                return Err(
                    "`image rm` by id is sent for an untagged build or an older version's image only"
                        .into(),
                );
            }
            let id = t.images[n].id.clone();
            if let Some(user) = t.containers.iter().find(|c| same_image(&c.image_id, &id)) {
                return refuse(
                    2,
                    format!(
                        "image used by {}: image is in use by a container: consider listing external containers and force-removing",
                        user.id
                    ),
                );
            }
            let image = t.images.remove(n);
            let untagged = image.names.iter().map(|n| format!("Untagged: {n}\n"));
            ok(untagged.collect::<String>() + &format!("Deleted: {id}\n"))
        }
        _ => Err("`image` answers `exists`, `inspect --format json` and `rm --` only".into()),
    }
}

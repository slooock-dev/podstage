//! What a fake host of the client contract answers and what its clients
//! send it, checked against `contracts/client-v2.json`: a test over a body
//! the service never sends, or over a request it would refuse, proves
//! nothing about the product.

use std::sync::OnceLock;

use podstage_proto::contract::{Contract, RouteSpec, check_sample};
use serde_json::Value;

/// `contracts/client-v2.json`, loaded once.
pub fn client() -> &'static Contract {
    static CONTRACT: OnceLock<Contract> = OnceLock::new();
    CONTRACT.get_or_init(|| {
        crate::must(
            Contract::load(include_str!("../../../contracts/client-v2.json")),
            "client contract",
        )
    })
}

/// The route of `method path`: a literal segment wins over a placeholder.
fn route(method: &str, path: &str) -> Option<&'static RouteSpec> {
    let path = path.split('?').next().unwrap_or(path);
    let matches = |template: &str| {
        let (a, b): (Vec<_>, Vec<_>) = (template.split('/').collect(), path.split('/').collect());
        a.len() == b.len() && a.iter().zip(&b).all(|(t, p)| t.starts_with('{') || t == p)
    };
    client()
        .routes
        .iter()
        .filter(|r| r.method == method && matches(&r.path))
        .min_by_key(|r| r.path.matches('{').count())
}

/// Why `body`, answered with `status`, is off the contract; None when it
/// fits or `status` is not the route's success. A route the contract lacks
/// is off too.
pub fn answer_off(method: &str, path: &str, status: u16, body: &Value) -> Option<String> {
    let Some(route) = route(method, path) else {
        return Some(format!("no route {method} {path}"));
    };
    if status != route.status {
        return None;
    }
    // An answer of alternatives (`A|B`) fits when one of them does.
    let checked: Vec<_> = route
        .responses()
        .map(|object| check_sample(client(), object, body))
        .collect();
    if checked.is_empty() || checked.iter().any(Result::is_ok) {
        return None;
    }
    let e = checked
        .into_iter()
        .find_map(Result::err)
        .unwrap_or_default();
    Some(format!("{method} {path} answers off the contract: {e}"))
}

/// Why the JSON body sent to `method path` is off the route's request
/// object; None when it fits, or the route takes no JSON.
pub fn request_off(method: &str, path: &str, body: &[u8]) -> Option<String> {
    let route = route(method, path)?;
    let object = route.request.as_deref().filter(|_| route.body == "json")?;
    let checked = match serde_json::from_slice::<Value>(body) {
        Ok(value) => check_sample(client(), object, &value),
        Err(e) => Err(format!("no JSON: {e}")),
    };
    let e = checked.err()?;
    Some(format!("{method} {path} sends off the contract: {e}"))
}

//! K2 settings / K3 ask answers: resolve user values against declared fields.
//! Secrets never enter the projection. Explicit `false` and optional empty strings are kept.

use crate::json::Json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolve {
    /// Required value missing or all-whitespace required text: block before start.
    Missing(String),
    /// Stored choice no longer among the options: the user must pick again.
    Reselect(String),
    /// Value of the wrong type.
    Invalid(String),
}

/// `fields` is a validated settings (or ask fields) array; `user` is an object of values.
pub fn resolve(fields: &[Json], user: &Json) -> Result<Json, Resolve> {
    let mut out: Vec<(String, Json)> = Vec::new();
    for f in fields {
        let key = f.get("key").and_then(Json::as_str).unwrap().to_string();
        let ty = f.get("type").and_then(Json::as_str).unwrap();
        if ty == "secret" { continue; }
        let required = f.get("required").and_then(Json::as_bool).unwrap();
        let value = user.get(&key).or_else(|| f.get("default")).cloned();
        let Some(v) = value else {
            if required { return Err(Resolve::Missing(key)); }
            continue;
        };
        match ty {
            "text" => {
                let s = v.as_str().ok_or_else(|| Resolve::Invalid(key.clone()))?;
                if required && s.trim().is_empty() { return Err(Resolve::Missing(key)); }
            }
            "boolean" => { v.as_bool().ok_or_else(|| Resolve::Invalid(key.clone()))?; }
            "choice" => {
                let s = v.as_str().ok_or_else(|| Resolve::Invalid(key.clone()))?;
                let opts = f.get("options").and_then(Json::as_arr).unwrap();
                if !opts.iter().any(|o| o.as_str() == Some(s)) { return Err(Resolve::Reselect(key)); }
            }
            _ => return Err(Resolve::Invalid(key)),
        }
        out.push((key, v));
    }
    Ok(Json::Obj(out))
}

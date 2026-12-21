//! Work order 21: the authorization plan (S1 order, S3 exact remembered scope).
//!
//! The host keeps the data categories the script could have touched so far; it never
//! guesses where a particular string came from. A remembered grant is reused only when
//! every field of its key is identical and it has not been revoked. Temporary sessions
//! neither read nor write remembered grants.

use crate::input::{Origin, Retention};
use cs_contract::errors::Code;
use cs_contract::ports::InputPayload;
use std::collections::{BTreeMap, BTreeSet};

/// Data categories (S3 "分类方法"). Text derivatives keep their parents' categories.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cat { Original, FileNameAttrs, Image, FileContent, Settings, Answer, ServiceResult(String), ToolOutput }

pub type Cats = BTreeSet<Cat>;

/// The name the grant page and the trace use for a category (S3 "接收范围").
pub fn cat_name(c: &Cat) -> String {
    match c {
        Cat::Original => "original".into(),
        Cat::FileNameAttrs => "fileNameAttrs".into(),
        Cat::Image => "image".into(),
        Cat::FileContent => "fileContent".into(),
        Cat::Settings => "settings".into(),
        Cat::Answer => "answer".into(),
        Cat::ServiceResult(s) => format!("serviceResult:{s}"),
        Cat::ToolOutput => "toolOutput".into(),
    }
}

/// Categories the input projection hands to JS.
pub fn input_cats(p: &InputPayload) -> Cats {
    match p {
        InputPayload::Text(_) => [Cat::Original].into(),
        // Files expose leaf names and attributes, never content.
        InputPayload::Files(_) => [Cat::FileNameAttrs].into(),
        InputPayload::Image { .. } => [Cat::Image].into(),
    }
}

pub fn kind_of(p: &InputPayload) -> &'static str {
    match p { InputPayload::Text(_) => "text", InputPayload::Files(_) => "files", InputPayload::Image { .. } => "image" }
}

/// One registered service operation (host-maintained, not author-declared).
#[derive(Clone, Debug)]
pub struct ServiceReg {
    pub service: &'static str,
    pub op: &'static str,
    pub endpoint: &'static str,
    pub policy_revision: u64,
    pub origins: &'static [Origin],
    pub input_kinds: &'static [&'static str],
    pub allowed: fn(&Cat, &str) -> bool,
    /// Online processing may be remembered; sending never is (one confirmation per send).
    pub rememberable: bool,
}

fn translate_allowed(c: &Cat, service: &str) -> bool {
    match c {
        Cat::Original | Cat::FileNameAttrs | Cat::Settings | Cat::Answer => true,
        Cat::ServiceResult(s) => s == service,
        Cat::Image | Cat::FileContent | Cat::ToolOutput => false,
    }
}
fn mail_allowed(c: &Cat, _service: &str) -> bool {
    match c {
        Cat::Original | Cat::FileNameAttrs | Cat::Image | Cat::FileContent | Cat::Settings | Cat::Answer => true,
        Cat::ServiceResult(s) => s == "translate.demo",
        Cat::ToolOutput => false,
    }
}

/// The synthetic test registrations of S3. Real registrations need independent review.
pub fn test_registry() -> Vec<ServiceReg> {
    vec![
        ServiceReg { service: "translate.demo", op: "process.translate", endpoint: "https://translate.example.invalid/v1", policy_revision: 1,
            origins: &[Origin::Selection, Origin::History], input_kinds: &["text", "files"], allowed: translate_allowed, rememberable: true },
        ServiceReg { service: "mail.demo", op: "mail.send", endpoint: "https://mail.example.invalid/v1", policy_revision: 1,
            origins: &[Origin::Selection, Origin::Screenshot, Origin::History], input_kinds: &["text", "image", "files"], allowed: mail_allowed, rememberable: false },
    ]
}

/// Everything a remembered online-processing scope is keyed on (S3). All fields must match.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GrantKey {
    pub user: String,
    pub install: String,
    pub source_proof: String,
    pub package_digest: String,
    pub version: String,
    pub review_unit: String,
    pub op: String,
    pub service: String,
    pub endpoint: String,
    pub service_policy_revision: u64,
    pub policy_revision: u64,
    pub account_revision: u64,
    pub purpose: String,
    pub origin: String,
    pub origin_app: String,
    pub original_kind: String,
    pub categories: Vec<Cat>,
}

/// Facts about this run that go into every key.
#[derive(Clone, Debug)]
pub struct RunFacts {
    pub user: String,
    pub install: String,
    pub source_proof: String,
    pub package_digest: String,
    pub version: String,
    pub review_unit: String,
    pub policy_revision: u64,
    pub account_revision: u64,
    pub origin: Origin,
    /// Verified source application, empty when it could not be verified.
    pub origin_app: String,
    pub retention: Retention,
    pub original_kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    Reuse,
    /// Show "only this time / remember this scope / deny" (prompts += 1).
    Ask { rememberable: bool },
    /// Send: preview this exact request and confirm (prompts += 1 per preview).
    Preview,
    Reject(Code),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer { Once, Remember, Deny }

/// Long-term grants. Revoking bumps the generation; nothing old is ever revived.
#[derive(Default, Debug)]
pub struct GrantStore { grants: BTreeMap<GrantKey, u64>, pub generation: u64 }
impl GrantStore {
    pub fn remember(&mut self, k: GrantKey) { self.grants.insert(k, self.generation); }
    pub fn has(&self, k: &GrantKey) -> bool { self.grants.get(k) == Some(&self.generation) }
    pub fn revoke_all(&mut self) { self.generation += 1; }
    pub fn len(&self) -> usize { self.grants.len() }
    pub fn is_empty(&self) -> bool { self.grants.is_empty() }
}

/// Per-run authorizer: accumulates categories, recomputes every request.
pub struct Authorizer<'a> {
    pub facts: RunFacts,
    pub registry: &'a [ServiceReg],
    pub cats: Cats,
    /// Grants given for this run only ("only this time" or just remembered), by exact key.
    session: BTreeSet<GrantKey>,
    pub prompts: u32,
}

impl<'a> Authorizer<'a> {
    pub fn new(facts: RunFacts, registry: &'a [ServiceReg], input: &InputPayload, has_settings: bool) -> Self {
        let mut cats = input_cats(input);
        if has_settings { cats.insert(Cat::Settings); }
        Authorizer { facts, registry, cats, session: BTreeSet::new(), prompts: 0 }
    }
    /// Each answer to a host form adds "answer"; each service return adds its result category.
    pub fn add(&mut self, c: Cat) { self.cats.insert(c); }

    fn reg(&self, op: &str, service: &str) -> Option<&ServiceReg> { self.registry.iter().find(|r| r.op == op && r.service == service) }

    pub fn key(&self, r: &ServiceReg) -> GrantKey {
        let f = &self.facts;
        GrantKey {
            user: f.user.clone(), install: f.install.clone(), source_proof: f.source_proof.clone(), package_digest: f.package_digest.clone(),
            version: f.version.clone(), review_unit: f.review_unit.clone(), op: r.op.into(), service: r.service.into(), endpoint: r.endpoint.into(),
            service_policy_revision: r.policy_revision, policy_revision: f.policy_revision, account_revision: f.account_revision,
            purpose: r.op.into(), origin: format!("{:?}", f.origin), origin_app: f.origin_app.clone(), original_kind: f.original_kind.into(),
            categories: self.cats.iter().cloned().collect(),
        }
    }

    /// What this request needs, computed from the categories held *now*.
    pub fn need(&self, op: &str, service: &str, store: &GrantStore) -> Need {
        let Some(r) = self.reg(op, service) else { return Need::Reject(Code::PermissionDenied) };
        if !r.origins.contains(&self.facts.origin) { return Need::Reject(Code::PermissionDenied); }
        if !r.input_kinds.contains(&self.facts.original_kind) { return Need::Reject(Code::PermissionDenied); }
        if self.cats.iter().any(|c| !(r.allowed)(c, r.service)) { return Need::Reject(Code::PermissionDenied); }
        if !r.rememberable { return Need::Preview; }
        let k = self.key(r);
        if self.session.contains(&k) { return Need::Reuse; }
        // An unverified source cannot carry a long-term grant; temporary never reads them.
        let may_remember = self.facts.retention != Retention::Temporary && !self.facts.origin_app.is_empty();
        if may_remember && store.has(&k) { return Need::Reuse; }
        Need::Ask { rememberable: may_remember }
    }

    /// Show the prompt and apply the user's answer. Returns whether the request may proceed.
    pub fn ask(&mut self, op: &str, service: &str, store: &mut GrantStore, answer: Answer) -> Result<(), Code> {
        let need = self.need(op, service, store);
        let Need::Ask { rememberable } = need else { panic!("ask without need: {need:?}") };
        self.prompts += 1;
        let r = self.reg(op, service).unwrap();
        let k = self.key(r);
        match answer {
            Answer::Deny => Err(Code::PermissionDenied),
            Answer::Once => { self.session.insert(k); Ok(()) }
            Answer::Remember => { if rememberable { store.remember(k.clone()); } self.session.insert(k); Ok(()) }
        }
    }

    /// The start-time plan: one line per declared service permission.
    pub fn plan(&self, perms: &[(&str, &str)], store: &GrantStore) -> Vec<(String, Need)> {
        perms.iter().map(|(op, svc)| (format!("{op}#{svc}"), self.need(op, svc, store))).collect()
    }
}

/// High-permission trust is per installed identity, version and content digest (S4).
/// This is the policy-level summary; the run path checks the full S4 record with
/// `cs_tool::TrustStore`. Both keep one trusted version per installation, so rolling back
/// to an older package never inherits trust (S4 "不能用…回退旧包自动继承"; review F-14).
#[derive(Default, Debug)]
pub struct HighTrust { trusted: BTreeSet<(String, String, String)> }
impl HighTrust {
    pub fn trust(&mut self, install: &str, version: &str, digest: &str) {
        self.trusted.retain(|(i, _, _)| i != install);
        self.trusted.insert((install.into(), version.into(), digest.into()));
    }
    pub fn is_trusted(&self, install: &str, version: &str, digest: &str) -> bool { self.trusted.contains(&(install.into(), version.into(), digest.into())) }
}

/// S1 decision order; a run stops at the first step in doubt.
pub const ORDER: [&str; 7] = ["sourcePolicy", "inputOwnership", "formatIdentityCompat", "tierCapability", "grantScope", "paramsBudget", "sideEffectRecheck"];

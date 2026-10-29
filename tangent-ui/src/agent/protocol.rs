//! The pinned DevTools protocol, for tests that must cover all of it.
//!
//! `cdp_protocol.json` is generated from the shared Chromium tree's PDL files
//! by `scripts/vendor-cdp-protocol.py`, whose `--check` mode fails when the
//! tree moves. Tests walk it so that a Chromium roll which adds a command,
//! an event or a field fails until someone classifies it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

const VENDORED: &str = include_str!("cdp_protocol.json");

#[derive(Deserialize)]
struct File {
    domains: Vec<Domain>,
}

#[derive(Deserialize)]
pub(crate) struct Domain {
    pub domain: String,
    pub commands: Vec<Command>,
    pub events: Vec<Event>,
    pub types: Vec<Type>,
}

#[derive(Deserialize)]
pub(crate) struct Command {
    pub name: String,
    pub returns: Vec<Field>,
}

#[derive(Deserialize)]
pub(crate) struct Event {
    pub name: String,
    pub params: Vec<Field>,
}

#[derive(Deserialize)]
pub(crate) struct Type {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub items: Option<String>,
    pub properties: Option<Vec<Field>>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Field {
    pub name: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub items: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

pub(crate) struct Protocol {
    pub domains: Vec<Domain>,
    types: BTreeMap<String, (String, usize, usize)>,
}

impl Protocol {
    pub fn load() -> Self {
        let file: File = serde_json::from_str(VENDORED).expect("vendored protocol parses");
        let mut types = BTreeMap::new();
        for (d, domain) in file.domains.iter().enumerate() {
            for (t, ty) in domain.types.iter().enumerate() {
                types.insert(
                    format!("{}.{}", domain.domain, ty.id),
                    (domain.domain.clone(), d, t),
                );
            }
        }
        Self {
            domains: file.domains,
            types,
        }
    }

    pub fn commands(&self) -> impl Iterator<Item = (String, &Command, &str)> {
        self.domains.iter().flat_map(|d| {
            d.commands
                .iter()
                .map(move |c| (format!("{}.{}", d.domain, c.name), c, d.domain.as_str()))
        })
    }

    pub fn events(&self) -> impl Iterator<Item = (String, &Event, &str)> {
        self.domains.iter().flat_map(|d| {
            d.events
                .iter()
                .map(move |e| (format!("{}.{}", d.domain, e.name), e, d.domain.as_str()))
        })
    }

    /// A field's type edge, resolved to a fully qualified type id. `None`
    /// for primitives.
    pub fn field_type(&self, domain: &str, field: &Field) -> Option<String> {
        let name = field.reference.as_ref().or(field.items.as_ref())?;
        self.qualify(domain, name)
    }

    pub fn qualify(&self, domain: &str, name: &str) -> Option<String> {
        let qualified = if name.contains('.') {
            name.to_string()
        } else {
            format!("{domain}.{name}")
        };
        self.types.contains_key(&qualified).then_some(qualified)
    }

    pub fn ty(&self, qualified: &str) -> (&str, &Type) {
        let (domain, d, t) = &self.types[qualified];
        (domain.as_str(), &self.domains[*d].types[*t])
    }

    /// Properties of an object type, following array aliases
    /// (`Network.Headers` has none: it is a free-form object).
    pub fn properties(&self, qualified: &str) -> Option<(&str, &[Field])> {
        let (domain, ty) = self.ty(qualified);
        if let Some(props) = &ty.properties {
            return Some((domain, props));
        }
        let inner = self.qualify(domain, ty.items.as_deref()?)?;
        self.properties(&inner)
    }

    /// Every type reachable from `start`, including itself.
    pub fn closure(&self, start: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![start.to_string()];
        while let Some(next) = stack.pop() {
            if !seen.insert(next.clone()) {
                continue;
            }
            let (domain, ty) = self.ty(&next);
            if let Some(items) = ty.items.as_deref().and_then(|i| self.qualify(domain, i)) {
                stack.push(items);
            }
            for field in ty.properties.iter().flatten() {
                if let Some(t) = self.field_type(domain, field) {
                    stack.push(t);
                }
            }
        }
        seen
    }
}

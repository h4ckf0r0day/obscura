//! Computed custom properties (`--name: value`) of one element.
//!
//! Component stylesheets declare a handful of custom properties on many
//! elements while the document root carries hundreds of inherited design tokens.
//! Each element therefore stores only its own changes as a layer on top of the
//! parent's map. Cloning is a reference-count increment.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Longest chain of layers a lookup may walk. Past it, the small layers above
/// the largest one are merged, so deep trees keep bounded lookups without
/// copying the design tokens again.
const MAX_DEPTH: usize = 8;

#[derive(Clone, Debug, Default)]
struct Layer {
    /// `None` hides a property inherited from `parent`.
    own: HashMap<String, Option<String>>,
    parent: Option<Rc<Layer>>,
    depth: usize,
}

#[derive(Clone, Debug, Default)]
pub struct CustomProperties(Option<Rc<Layer>>);

impl CustomProperties {
    pub fn new() -> Self {
        Self::default()
    }

    fn layers(&self) -> impl Iterator<Item = &Layer> {
        std::iter::successors(self.0.as_deref(), |layer| layer.parent.as_deref())
    }

    pub fn get(&self, name: &str) -> Option<&String> {
        self.layers()
            .find_map(|layer| layer.own.get(name))
            .and_then(Option::as_ref)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn insert(&mut self, name: String, value: String) {
        self.own_mut().insert(name, Some(value));
    }

    pub fn remove(&mut self, name: &str) {
        if self.contains_key(name) {
            self.own_mut().insert(name.to_string(), None);
        }
    }

    /// Every visible property, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        let mut seen = HashSet::new();
        self.layers()
            .flat_map(|layer| &layer.own)
            .filter(move |(name, _)| seen.insert(name.as_str()))
            .filter_map(|(name, value)| Some((name, value.as_ref()?)))
    }

    pub fn values(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(_, value)| value)
    }

    /// The top layer, which is private to this map. A map that shares its top
    /// layer with another one gets a new layer first.
    fn own_mut(&mut self) -> &mut HashMap<String, Option<String>> {
        if !self.0.as_mut().is_some_and(|top| Rc::get_mut(top).is_some()) {
            self.push_layer();
        }
        let top = self.0.as_mut().and_then(Rc::get_mut);
        &mut top.expect("a new layer is not shared").own
    }

    fn push_layer(&mut self) {
        let mut own = HashMap::new();
        let mut parent = self.0.take();
        if parent.as_ref().is_some_and(|layer| layer.depth >= MAX_DEPTH) {
            let chain = std::iter::successors(parent, |layer| layer.parent.clone())
                .collect::<Vec<_>>();
            let largest = (0..chain.len())
                .max_by_key(|&index| chain[index].own.len())
                .filter(|&index| index >= MAX_DEPTH / 2);
            let base = largest.unwrap_or(chain.len() - 1);
            for layer in &chain[..base] {
                for (name, value) in &layer.own {
                    if !own.contains_key(name) {
                        own.insert(name.clone(), value.clone());
                    }
                }
            }
            parent = Some(Rc::clone(&chain[base]));
        }
        let depth = parent.as_ref().map_or(1, |layer| layer.depth + 1);
        self.0 = Some(Rc::new(Layer { own, parent, depth }));
    }
}

impl PartialEq for CustomProperties {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.0, &other.0) {
            (Some(left), Some(right)) => Rc::ptr_eq(left, right),
            (left, right) => left.is_none() && right.is_none(),
        };
        same || (self.iter().all(|(name, value)| other.get(name) == Some(value))
            && other.iter().all(|(name, _)| self.contains_key(name)))
    }
}

impl FromIterator<(String, String)> for CustomProperties {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(entries: I) -> Self {
        let mut properties = Self::new();
        for (name, value) in entries {
            properties.insert(name, value);
        }
        properties
    }
}

impl<const N: usize> From<[(String, String); N]> for CustomProperties {
    fn from(entries: [(String, String); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl std::ops::Index<&str> for CustomProperties {
    type Output = String;

    fn index(&self, name: &str) -> &String {
        self.get(name).expect("no such custom property")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_maps_match_plain_maps() {
        // Deterministic pseudo-random walk over a tree of inherited maps.
        let mut state = 0x2545_f491_u32;
        let mut random = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize % bound
        };
        let mut maps = vec![(CustomProperties::new(), HashMap::<String, String>::new())];
        for step in 0..400 {
            let (mut layered, mut plain) = maps[maps.len() - 1 - random(maps.len().min(3))].clone();
            for _ in 0..random(6) {
                let name = format!("--p{}", random(24));
                if random(4) == 0 {
                    layered.remove(&name);
                    plain.remove(&name);
                } else {
                    layered.insert(name.clone(), step.to_string());
                    plain.insert(name, step.to_string());
                }
            }
            maps.push((layered, plain));
        }
        // Checked at the end, so later writes are also proven not to leak into
        // the maps they were derived from.
        for (layered, plain) in &maps {
            assert!(layered.layers().count() <= MAX_DEPTH);
            let visible = layered
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>();
            assert_eq!(visible.len(), plain.len());
            assert_eq!(&visible.into_iter().collect::<HashMap<_, _>>(), plain);
            for index in 0..24 {
                let name = format!("--p{index}");
                assert_eq!(layered.get(&name), plain.get(&name));
                assert_eq!(layered.contains_key(&name), plain.contains_key(&name));
            }
        }
    }
}

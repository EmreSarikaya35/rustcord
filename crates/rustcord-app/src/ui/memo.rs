//! Remembers the last value built for a key.
//!
//! The window is redrawn for every scrolled frame and every keystroke. What
//! the sidebars show only changes when data or selection change, so their
//! models are kept between frames instead of being gathered again.

use std::rc::Rc;

pub(crate) struct Memo<K, V> {
    slot: Option<(K, Rc<V>)>,
}

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self { slot: None }
    }
}

impl<K: PartialEq, V> Memo<K, V> {
    /// The remembered value, if it was built for this key.
    pub(crate) fn get(&self, key: &K) -> Option<Rc<V>> {
        self.slot
            .as_ref()
            .filter(|(known, _)| known == key)
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn put(&mut self, key: K, value: V) -> Rc<V> {
        let value = Rc::new(value);
        self.slot = Some((key, value.clone()));
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pattern the sidebars use, with a count of how often they build.
    fn model(memo: &mut Memo<u64, Vec<u32>>, epoch: u64, builds: &mut u32) -> Rc<Vec<u32>> {
        if let Some(model) = memo.get(&epoch) {
            return model;
        }
        *builds += 1;
        memo.put(epoch, vec![epoch as u32])
    }

    #[test]
    fn a_model_is_built_once_until_something_changes() {
        let mut memo = Memo::default();
        let mut builds = 0;
        // Three frames with nothing new: one build.
        for _ in 0..3 {
            assert_eq!(*model(&mut memo, 1, &mut builds), vec![1]);
        }
        assert_eq!(builds, 1);
        // An event moved the epoch on: built again, once.
        assert_eq!(*model(&mut memo, 2, &mut builds), vec![2]);
        model(&mut memo, 2, &mut builds);
        assert_eq!(builds, 2);
    }
}

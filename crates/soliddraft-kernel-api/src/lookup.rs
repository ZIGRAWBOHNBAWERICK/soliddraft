//! Finding items of a list by a key of theirs.

use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash};

/// Where the items of a list are by a key of theirs. It holds a number for each key and not the
/// key, so it is small, and whoever asks compares the item it finds: two keys can share a number.
///
/// A body can have hundreds of thousands of faces. Whatever asks something of each of them looks
/// it up here, made once for the list, and never searches the list.
#[derive(Clone, Debug, Default)]
pub struct Lookup(Vec<(u64, u32)>);

impl Lookup {
    /// The places of these keys. A key can have several, and an item several keys.
    pub fn new<K: Hash>(keys: impl IntoIterator<Item = (K, usize)>) -> Self {
        let mut places: Vec<_> = keys.into_iter().map(|(key, place)| (number(&key), place as u32)).collect();
        places.sort_unstable();
        places.dedup();
        Lookup(places)
    }

    /// The places that may be those of `key`, in the order of the list.
    pub fn places<'a, K: Hash + ?Sized>(&'a self, key: &K) -> impl Iterator<Item = usize> + use<'a, K> {
        let number = number(key);
        let first = self.0.partition_point(|(other, _)| *other < number);
        self.0[first..].iter().take_while(move |(other, _)| *other == number).map(|(_, place)| *place as usize)
    }
}

fn number<K: Hash + ?Sized>(key: &K) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_finds_its_places_in_order() {
        let names = ["b", "a", "b", "c", "b"];
        let lookup = Lookup::new(names.iter().enumerate().map(|(place, name)| (*name, place)));
        assert_eq!(lookup.places("b").collect::<Vec<_>>(), [0, 2, 4]);
        assert_eq!(lookup.places("c").collect::<Vec<_>>(), [3]);
        assert_eq!(lookup.places("d").count(), 0);
    }
}

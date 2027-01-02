// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Debug;
use std::hash::Hash;

use xilem_core::anymore::AnyDebug;

use crate::Symbol;
use crate::internals::GlobalQueue;
use crate::symbol::SymbolId;

#[derive(Debug, Default)]
pub(crate) struct Requests {
    // Each map counts the live registrations for one symbol.
    maps: HashMap<SymbolId, Box<dyn AnyDebug>>,
    types: HashMap<SymbolId, TypeInfo>,
}

#[derive(Debug)]
struct TypeInfo(TypeId, &'static str);

impl Requests {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[track_caller]
    pub(crate) fn register_request<Req: Debug + Clone + Eq + Hash + 'static>(
        &mut self,
        queue: &mut GlobalQueue,
        symbol: Symbol<Req>,
        request_key: Req,
    ) {
        self.register_type(symbol);
        match self.map(symbol).entry(request_key) {
            Entry::Occupied(mut entry) => *entry.get_mut() += 1,
            Entry::Vacant(entry) => {
                queue.push_new_request(symbol, entry.key().clone());
                entry.insert(1);
            }
        }
    }

    #[track_caller]
    pub(crate) fn cancel_request<Req: Debug + Clone + Eq + Hash + 'static>(
        &mut self,
        queue: &mut GlobalQueue,
        symbol: Symbol<Req>,
        request_key: Req,
    ) {
        self.register_type(symbol);
        match self.map(symbol).entry(request_key.clone()) {
            Entry::Occupied(entry) if *entry.get() == 1 => {
                entry.remove();
                queue.push_request_canceled(symbol, request_key);
            }
            Entry::Occupied(mut entry) => *entry.get_mut() -= 1,
            Entry::Vacant(entry) => {
                panic!(
                    "Canceling request for {:?} which is already canceled",
                    entry.key()
                );
            }
        }
    }

    #[track_caller]
    fn register_type<Req: 'static>(&mut self, symbol: Symbol<Req>) {
        match self.types.entry(symbol.id()) {
            Entry::Occupied(entry) => {
                let &TypeInfo(type_id, type_name) = entry.get();
                if type_id != TypeId::of::<Req>() {
                    let current = std::any::type_name::<Req>();
                    panic!(
                        "Request with {symbol} has inconsistent type: previous was {type_name}, current type is {current}"
                    );
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(TypeInfo(TypeId::of::<Req>(), std::any::type_name::<Req>()));
            }
        }
    }

    fn map<Req: Debug + Clone + Eq + Hash + 'static>(
        &mut self,
        symbol: Symbol<Req>,
    ) -> &mut HashMap<Req, usize> {
        let any_map = self
            .maps
            .entry(symbol.id())
            .or_insert_with(|| Box::new(HashMap::<Req, usize>::new()));
        any_map
            .downcast_mut::<HashMap<Req, usize>>()
            .expect("Types should always match")
    }
}

#[cfg(test)]
mod tests {
    use super::{GlobalQueue, Requests};
    use crate::{GlobalMessage, Symbol};

    const FIRST: Symbol<u32> = Symbol::new("first-request");
    const SECOND: Symbol<u32> = Symbol::new("second-request");

    #[test]
    fn requests_keep_their_symbol_when_key_types_match() {
        let mut requests = Requests::new();
        let mut queue = GlobalQueue::new();
        for symbol in [FIRST, SECOND] {
            requests.register_request(&mut queue, symbol, 42);
        }
        for symbol in [FIRST, SECOND] {
            requests.cancel_request(&mut queue, symbol, 42);
        }

        for (message, expected, other) in [
            (queue.queue.pop_front(), FIRST, SECOND),
            (queue.queue.pop_front(), SECOND, FIRST),
        ] {
            let Some(GlobalMessage::NewRequest(mut key)) = message else {
                panic!("expected a new request");
            };
            assert_eq!(other.try_take(&mut key), None);
            assert_eq!(expected.try_take(&mut key), Some(42));
            assert_eq!(expected.try_take(&mut key), None);
        }
        for (message, expected, other) in [
            (queue.queue.pop_front(), FIRST, SECOND),
            (queue.queue.pop_front(), SECOND, FIRST),
        ] {
            let Some(GlobalMessage::RequestCanceled(mut key)) = message else {
                panic!("expected a canceled request");
            };
            assert_eq!(other.try_take(&mut key), None);
            assert_eq!(expected.try_take(&mut key), Some(42));
            assert_eq!(expected.try_take(&mut key), None);
        }
        assert!(queue.queue.is_empty());
    }

    #[test]
    fn request_keys_retained_under_churn_are_bounded_by_live_keys() {
        let mut requests = Requests::new();
        let mut queue = GlobalQueue::new();
        requests.register_request(&mut queue, FIRST, 0);
        queue.queue.clear();

        for key in 1..=1024 {
            requests.register_request(&mut queue, FIRST, key);
            let Some(GlobalMessage::NewRequest(mut message)) = queue.queue.pop_front() else {
                panic!("expected a new request");
            };
            assert_eq!(FIRST.try_take(&mut message), Some(key));

            requests.register_request(&mut queue, FIRST, key);
            requests.cancel_request(&mut queue, FIRST, key);
            assert!(queue.queue.is_empty());

            requests.cancel_request(&mut queue, FIRST, key);
            let Some(GlobalMessage::RequestCanceled(mut message)) = queue.queue.pop_front() else {
                panic!("expected a canceled request");
            };
            assert_eq!(FIRST.try_take(&mut message), Some(key));
        }

        let map = requests.map(FIRST);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key(&0));
    }
}

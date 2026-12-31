//! How a tap presses: once or twice, with which button, and what is held down.

use spul_protocol::protocol::{ActPerformParams, Button, Error, ErrorKind, Intent, Modifier};

use crate::ActResult;

/// A tap that is more than one press of the left button.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tap {
    /// Whether it is a double click.
    pub twice: bool,
    pub button: Button,
    /// The keys that are down meanwhile, in the order they go down.
    pub holding: Vec<Modifier>,
}

impl Tap {
    pub(crate) fn of(params: &ActPerformParams) -> ActResult<Tap> {
        let refused = |why: &str| Err(Error::new(ErrorKind::InvalidParams, why));
        let given = params.times.is_some() || params.button.is_some() || params.holding.is_some();
        if given && params.intent != Intent::Tap {
            return refused("times, button and holding are of a tap");
        }
        let holding = params.holding.clone().unwrap_or_default();
        let again = |(i, key)| holding[..i].contains(key);
        if holding.iter().enumerate().any(again) {
            return refused("holding names a key twice");
        }
        Ok(Tap {
            twice: match params.times {
                None | Some(1) => false,
                Some(2) => true,
                Some(_) => return refused("a tap presses 1 or 2 times"),
            },
            button: params.button.unwrap_or_default(),
            holding,
        })
    }

    pub(crate) fn is_plain(&self) -> bool {
        *self == Tap::default()
    }

    /// How often the button goes down.
    pub fn presses(&self) -> usize {
        1 + usize::from(self.twice)
    }
}

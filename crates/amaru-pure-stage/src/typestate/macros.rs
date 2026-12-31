// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Surface syntax for states, remainders, roles, and mailboxes.
//!
//! `typestate_par!` splits on the first `=> State`: `|` before that is parallel
//! sequences (one [`Then`](crate::typestate::Then) inside [`Par`](crate::typestate::Par));
//! `|` after starts another choice alternative (n-way [`Choice`](crate::typestate::Choice)
//! of `Then`). A lone ident is `Choice<(Then<Par<()>, S>,)>`. Sequences, parallel
//! branches, and choice alternatives are tuples of length at most 10.
//! [`star`]`(A, B)` is `Repeat` of that sequence. Grouped [`on_receive`] builds
//! the input enum and [`ExtractInput`](crate::typestate::ExtractInput).
//! [`define_messages`](crate::define_messages) generates a struct per variant plus [`From`] /
//! [`FromMailbox`](crate::typestate::FromMailbox); [`define_mailbox`](crate::define_mailbox) wraps
//! already-defined payload types.

/// Declare protocol states and the live enum that holds them.
///
/// Names before `;` are initial (constructible via
/// [`initial_state`](crate::typestate::initial_state)); the rest are only
/// produced by [`SessionOps::finish`](crate::typestate::SessionOps::finish). Each
/// enum variant holds the matching typed state; wrap `finish()` / `initial_state()`
/// with [`Into`].
///
/// ```ignore
/// make_states!(Live { Idle; Busy, Done });
/// // Live::from(initial_state::<Idle>())
/// // Live::from(session.finish())
///
/// make_states!(Live as LiveIn { Idle(IdleIn); Signed(!) });
/// // The input enum is named by the caller, as in `on_receive!(Idle as IdleIn { ... })`.
/// // Live::convert_input(self, msg) -> Result<LiveIn, (Live, M)>
/// // LiveIn::Idle(Idle, IdleIn) keeps the token. Signed's input is uninhabited,
/// // so that Ok arm cannot occur; Err gives the Live back.
///
/// make_states!(Live as LiveIn { Idle(IdleIn); Done(DoneIn) } internal Step(StepIn));
/// // Internal states stay out of Live and LiveIn. convert_input matches live states only.
///
/// make_states!(Live { Idle; Busy, Done } switch Idle, terminal Done);
/// // OccupancyOf: Idle is Switch, Done is Terminal, Busy is Remote
///
/// make_states!(Live { Idle; Hold, Done } switch Idle | Hold, terminal Done);
/// // Idle and Hold are both Switch
/// ```
///
/// After the brace, `internal $State, …` declares states that cannot be returned:
/// they are not variants of the live enum and have no `From` impl, so a handler
/// cannot put them in the live enum. An internal state is not initial. `switch $State` names
/// the CIP-0164 switch state (need not be initial). `switch A | B` names more
/// than one. `terminal $State` names a state with no agency. Remaining
/// variants are remote agency.
/// [`OccupancyOf`](crate::typestate::OccupancyOf) is generated only when
/// `switch` is present.
/// [`DescribeStates`](crate::typestate::DescribeStates) is always generated;
/// its occupancy map is empty without `switch`.
/// [`type_graph`](crate::typestate::TypeGraph) is generated on the live enum.
/// That function is not generic, so its
/// [`DescribeReceives`](crate::typestate::DescribeReceives) bounds are checked
/// for every variant when the caller is compiled, whether or not `type_graph()`
/// is called. Unused terminals need an empty grouped
/// [`on_receive`](crate::on_receive): `on_receive!(Done as DoneIn {})`.
#[macro_export]
macro_rules! make_states {
    ($vis:vis $enum:ident as $inputs:ident { $($init:ident ($init_in:ty)),+ $(,)?; $($other:ident ($other_in:ty)),+ $(,)? }) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_live_input!($vis $inputs $enum { $($init ($init_in)),+, $($other ($other_in)),+ });
    };
    ($vis:vis $enum:ident as $inputs:ident { $($init:ident ($init_in:ty)),+ $(,)? }) => {
        $crate::typestate_state_structs!($vis $($init),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+ } internal []);
        $crate::typestate_live_input!($vis $inputs $enum { $($init ($init_in)),+ });
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } switch $switch:ident $(| $switches:ident)+ , terminal $term:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, [$switch $(, $switches)*], $term);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch [$switch $(, $switches)*], terminal $term);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } switch $switch:ident, terminal $term:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch, $term);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch $switch, terminal $term);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } switch $switch:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch $switch);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? }) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ;);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)? } switch $switch:ident, terminal $term:ident) => {
        $crate::typestate_state_structs!($vis $($init),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch, $term);
        $crate::typestate_describe_states!($enum ; $($init),+ ; ; switch $switch, terminal $term);
        $crate::typestate_type_graph!($enum ; $($init),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)? } switch $switch:ident) => {
        $crate::typestate_state_structs!($vis $($init),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch);
        $crate::typestate_describe_states!($enum ; $($init),+ ; ; switch $switch);
        $crate::typestate_type_graph!($enum ; $($init),+ ; );
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)? }) => {
        $crate::typestate_state_structs!($vis $($init),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+ } internal []);
        $crate::typestate_describe_states!($enum ; $($init),+ ; ;);
        $crate::typestate_type_graph!($enum ; $($init),+ ; );
    };
    ($vis:vis $enum:ident as $inputs:ident { $($init:ident ($init_in:ty)),+ $(,)?; $($other:ident ($other_in:ty)),+ $(,)? } internal $($internal:ident ($internal_in:ty)),+) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+, $($internal),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_live_input!($vis $inputs $enum { $($init ($init_in)),+, $($other ($other_in)),+ });
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ;);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+, $($internal),+ ; $($internal),+);
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } internal $($internal:ident),+ switch $switch:ident $(| $switches:ident)+ , terminal $term:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+, $($internal),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, [$switch $(, $switches)*], $term);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch [$switch $(, $switches)*], terminal $term);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+, $($internal),+ ; $($internal),+);
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } internal $($internal:ident),+ switch $switch:ident, terminal $term:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+, $($internal),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch, $term);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch $switch, terminal $term);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+, $($internal),+ ; $($internal),+);
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } internal $($internal:ident),+ switch $switch:ident) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+, $($internal),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_occupancy!($enum, $switch);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ; switch $switch);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+, $($internal),+ ; $($internal),+);
    };
    ($vis:vis $enum:ident { $($init:ident),+ $(,)?; $($other:ident),+ $(,)? } internal $($internal:ident),+) => {
        $crate::typestate_state_structs!($vis $($init),+ ; $($other),+, $($internal),+);
        $crate::typestate_live_enum!($vis $enum { $($init),+, $($other),+ } internal []);
        $crate::typestate_describe_states!($enum ; $($init),+ ; $($other),+ ;);
        $crate::typestate_type_graph!($enum ; $($init),+, $($other),+, $($internal),+ ; $($internal),+);
    };
}

/// An internal state cannot be initial: the stage starts by returning that state.
#[macro_export]
#[doc(hidden)]
macro_rules! typestate_not_initial {
    ($($init:ident),+ ; $($internal:ident),+) => {
        $($(
            const _: () = assert!(stringify!($init) != stringify!($internal), "an internal state cannot be initial");
        )+)+
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_type_graph {
    ($enum:ident ; $($state:ident),+ ; $($internal:ident),*) => {
        impl $enum {
            /// Remainder graph for every state in this live enum.
            ///
            /// This function is not generic, so the bounds below are checked when
            /// the caller is compiled, whether or not anything calls it. Each state
            /// must have a grouped [`on_receive`](crate::on_receive), including empty
            /// `on_receive!(Done as DoneIn {})` for unused terminals.
            #[allow(dead_code)]
            pub fn type_graph() -> $crate::typestate::TypeGraph
            where
                $($state: $crate::typestate::DescribeReceives),+
            {
                $crate::typestate::TypeGraph::new(
                    <Self as $crate::typestate::DescribeStates>::initial(),
                    <Self as $crate::typestate::DescribeStates>::describe_states(),
                    ::std::collections::BTreeMap::from([
                        $(
                            (
                                <$state as $crate::typestate::State>::NAME,
                                <$state as $crate::typestate::DescribeReceives>::describe_receives(),
                            ),
                        )+
                    ]),
                    ::std::collections::BTreeSet::from([
                        $( <$internal as $crate::typestate::State>::NAME ),*
                    ]),
                )
            }
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_occupancy {
    ($enum:ident, [$($switch:ident),+], $term:ident) => {
        impl $crate::typestate::OccupancyOf for $enum {
            fn occupancy(&self) -> $crate::typestate::Occupancy {
                #[allow(clippy::wildcard_enum_match_arm)]
                match self {
                    $(Self::$switch(_) => $crate::typestate::Occupancy::Switch,)+
                    Self::$term(_) => $crate::typestate::Occupancy::Terminal,
                    _ => $crate::typestate::Occupancy::Remote,
                }
            }
        }
    };
    ($enum:ident, $switch:ident, $term:ident) => {
        impl $crate::typestate::OccupancyOf for $enum {
            fn occupancy(&self) -> $crate::typestate::Occupancy {
                #[allow(clippy::wildcard_enum_match_arm)]
                match self {
                    Self::$switch(_) => $crate::typestate::Occupancy::Switch,
                    Self::$term(_) => $crate::typestate::Occupancy::Terminal,
                    _ => $crate::typestate::Occupancy::Remote,
                }
            }
        }
    };
    ($enum:ident, $switch:ident) => {
        impl $crate::typestate::OccupancyOf for $enum {
            fn occupancy(&self) -> $crate::typestate::Occupancy {
                #[allow(clippy::wildcard_enum_match_arm)]
                match self {
                    Self::$switch(_) => $crate::typestate::Occupancy::Switch,
                    _ => $crate::typestate::Occupancy::Remote,
                }
            }
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_describe_states {
    ($enum:ident ; $init:ident $(, $init_rest:ident)* ; $($other:ident),* ; $($occ:tt)*) => {
        impl $crate::typestate::DescribeStates for $enum {
            fn initial() -> $crate::typestate::StateName {
                <$init as $crate::typestate::State>::NAME
            }

            fn describe_states() -> ::std::collections::BTreeMap<
                $crate::typestate::StateName,
                $crate::typestate::Occupancy,
            > {
                $crate::typestate_occupancy_map!($($occ)* ; $init $(, $init_rest)* $(, $other)*)
            }
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_occupancy_map {
    ( ; $($state:ident),+) => {
        ::std::collections::BTreeMap::new()
    };
    (switch [$($switch:ident),+], terminal $term:ident ; $($state:ident),+) => {{
        #[allow(unused_macro_rules)]
        macro_rules! __typestate_occ {
            $(
                ($switch) => {
                    $crate::typestate::Occupancy::Switch
                };
            )+
            ($term) => {
                $crate::typestate::Occupancy::Terminal
            };
            ($_other:ident) => {
                $crate::typestate::Occupancy::Remote
            };
        }
        ::std::collections::BTreeMap::from([
            $(
                (
                    <$state as $crate::typestate::State>::NAME,
                    __typestate_occ!($state),
                ),
            )+
        ])
    }};
    (switch $switch:ident, terminal $term:ident ; $($state:ident),+) => {{
        #[allow(unused_macro_rules)]
        macro_rules! __typestate_occ {
            ($switch) => {
                $crate::typestate::Occupancy::Switch
            };
            ($term) => {
                $crate::typestate::Occupancy::Terminal
            };
            ($_other:ident) => {
                $crate::typestate::Occupancy::Remote
            };
        }
        ::std::collections::BTreeMap::from([
            $(
                (
                    <$state as $crate::typestate::State>::NAME,
                    __typestate_occ!($state),
                ),
            )+
        ])
    }};
    (switch $switch:ident ; $($state:ident),+) => {{
        #[allow(unused_macro_rules)]
        macro_rules! __typestate_occ {
            ($switch) => {
                $crate::typestate::Occupancy::Switch
            };
            ($_other:ident) => {
                $crate::typestate::Occupancy::Remote
            };
        }
        ::std::collections::BTreeMap::from([
            $(
                (
                    <$state as $crate::typestate::State>::NAME,
                    __typestate_occ!($state),
                ),
            )+
        ])
    }};
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_state_structs {
    ($vis:vis $($init:ident),+ ; $($other:ident),+) => {
        $(
            #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
            $vis struct $init($crate::typestate::Marker);
            impl $crate::typestate::State for $init {
                const NAME: &'static str = stringify!($init);
                fn make(marker: $crate::typestate::Marker) -> Self {
                    $init(marker)
                }
                type Initial = $crate::typestate::InitialState;
            }
        )*
        $(
            #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
            $vis struct $other($crate::typestate::Marker);
            impl $crate::typestate::State for $other {
                const NAME: &'static str = stringify!($other);
                fn make(marker: $crate::typestate::Marker) -> Self {
                    $other(marker)
                }
                type Initial = $crate::typestate::NotInitialState;
            }
        )*
    };
    ($vis:vis $($init:ident),+) => {
        $(
            #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
            $vis struct $init($crate::typestate::Marker);
            impl $crate::typestate::State for $init {
                const NAME: &'static str = stringify!($init);
                fn make(marker: $crate::typestate::Marker) -> Self {
                    $init(marker)
                }
                type Initial = $crate::typestate::InitialState;
            }
        )*
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_live_enum {
    ($vis:vis $name:ident { $($state:ident),+ $(,)? } internal $internal:tt) => {
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        $vis enum $name {
            $($state($state),)+
        }

        $(
            impl ::core::convert::From<$state> for $name {
                fn from(state: $state) -> Self {
                    $name::$state(state)
                }
            }
        )+
    };
}

/// `Live::convert_input` and the enum that pairs each state token with its message.
///
/// `State(!)` is an internal state: that `Ok` variant is uninhabited, and a
/// mailbox message is returned with the token.
#[macro_export]
#[doc(hidden)]
macro_rules! typestate_live_input {
    ($vis:vis $inputs:ident $enum:ident { $($spec:tt)* }) => {
        $crate::typestate_live_input!(@go $vis $inputs $enum [] $($spec)*);
    };
    (@go $vis:vis $inputs:ident $enum:ident [$($state:ident $input:ty)*] $next:ident (!) $(, $($rest:tt)*)?) => {
        $crate::typestate_live_input!(@go $vis $inputs $enum [$($state $input)* $next !] $($($rest)*)?);
    };
    (@go $vis:vis $inputs:ident $enum:ident [$($state:ident $input:ty)*] $next:ident ($ty:ty) $(, $($rest:tt)*)?) => {
        $crate::typestate_live_input!(@go $vis $inputs $enum [$($state $input)* $next $ty] $($($rest)*)?);
    };
    (@go $vis:vis $inputs:ident $enum:ident [$($state:ident $input:ty)*]) => {
        $vis enum $inputs {
            $($state($state, $input),)*
        }

        impl $enum {
            /// Consume this live state and classify `msg`.
            ///
            /// `Ok` is the same state token paired with an admissible input.
            /// `Err` is that token and the original message: the input is not
            /// admissible here, or this state is internal (`!`).
            pub fn convert_input<M>(self, msg: M) -> ::core::result::Result<$inputs, (Self, M)>
            where
                $($input: $crate::typestate::ExtractInput<M>,)*
            {
                // `!` is uninhabited, so the `Ok` arm of an internal state never runs.
                #[allow(unreachable_code)]
                match self {
                    $(
                        Self::$state(state) => {
                            match <$input as $crate::typestate::ExtractInput<M>>::extract(msg) {
                                Ok(input) => Ok($inputs::$state(state, input)),
                                Err(msg) => Err((Self::$state(state), msg)),
                            }
                        }
                    )*
                }
            }
        }
    };
}

/// [`MessageLabel`](crate::typestate::MessageLabel) and `LABEL` for a type whose `stringify!` is a graph name.
///
/// Used by [`define_messages`](crate::define_messages) and by local/plumbing
/// inputs (`Pull`, `Fetch`, …) that are not message payloads.
#[macro_export]
macro_rules! impl_label {
    ($name:ident) => {
        impl $crate::typestate::MessageLabel for $name {
            fn label(&self) -> &'static str {
                stringify!($name)
            }
        }

        impl $name {
            /// `MessageLabel` for this type without constructing a value.
            #[allow(dead_code)]
            pub const LABEL: &'static dyn $crate::typestate::MessageLabel = {
                struct __Label;
                impl $crate::typestate::MessageLabel for __Label {
                    fn label(&self) -> &'static str {
                        stringify!($name)
                    }
                }
                &__Label
            };
        }
    };
}

/// A ZST tag naming a send destination (`Send<$name, T>`).
#[macro_export]
macro_rules! define_role_tag {
    ($vis:vis $name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        $vis struct $name;

        impl $crate::typestate::RoleTag for $name {
            const NAME: &'static str = stringify!($name);
        }
    };
}

/// A [`StageRef<$mailbox>`](crate::StageRef) wrapper that claims role tag `$tag`.
///
/// [`Send<$tag, T>`](crate::typestate::Send) is usable with a `$name` value
/// when `$mailbox: From<T>`.
#[macro_export]
macro_rules! define_role {
    ($vis:vis $name:ident, $tag:ty, $mailbox:ty) => {
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        $vis struct $name($crate::StageRef<$mailbox>);

        impl $name {
            pub fn new(stage: $crate::StageRef<$mailbox>) -> Self {
                Self(stage)
            }
        }

        impl $crate::typestate::Role<$tag> for $name {
            type Mailbox = $mailbox;

            fn mailbox(&self) -> &$crate::StageRef<$mailbox> {
                &self.0
            }
        }
    };
}

/// A stage mailbox: uniquely named cases wrapping protocol payloads.
///
/// Generates [`From`] into the mailbox (for [`Send`](crate::typestate::Send))
/// and [`FromMailbox`](crate::typestate::FromMailbox) the other way (for
/// [`convert_input`](crate::typestate::State::convert_input)). Extra attributes
/// (including additional `#[derive]`) are placed on the enum beside the
/// default `Debug, Clone, PartialEq, Eq, Serialize, Deserialize`.
///
/// When the payloads do not yet exist as types, use [`define_messages`](crate::define_messages)
/// instead: it generates a struct per variant and the same conversions.
#[macro_export]
macro_rules! define_mailbox {
    ($(#[$attr:meta])* $vis:vis $name:ident { $($var:ident ($ty:ty)),+ $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        $vis enum $name {
            $($var($ty),)+
        }

        $crate::define_mailbox_conversions!($name { $($var ($ty)),+ });
    };
}

/// Declare a protocol message enum together with a struct per variant.
///
/// Each variant becomes a type of the same name. The enum wraps those
/// structs (`Message::RequestRange(RequestRange { .. })`). [`From`] into
/// the enum and [`FromMailbox`](crate::typestate::FromMailbox) the other
/// way are generated so the variants work with [`Send`](crate::typestate::Send)
/// and [`convert_input`](crate::typestate::State::convert_input).
///
/// `#[derive(...)]` on the enum is applied to the enum **and** every
/// variant struct. Other attributes and doc comments on the enum stay on
/// the enum. Attributes on a variant (including extra `#[derive]`) apply
/// only to that struct. Further impls (`Encode`, `message_type`, …) can
/// be written as usual after the macro.
///
/// ```ignore
/// define_messages! {
///     #[derive(Debug, Clone, PartialEq, Eq)]
///     pub enum Message {
///         RequestRange { from: Point, through: Point },
///         #[derive(Copy)]
///         ClientDone,
///         Block(Vec<u8>),
///     }
/// }
/// // RequestRange { from, through }.into() == Message::RequestRange(...)
/// ```
#[macro_export]
macro_rules! define_messages {
    (
        $(#[$attr:meta])*
        $vis:vis enum $name:ident {
            $($body:tt)*
        }
    ) => {
        $crate::define_messages_emit! {
            attrs = [$(#[$attr])*]
            vis = $vis
            name = $name
            body = [$($body)*]
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! define_mailbox_conversions {
    ($name:ident { $($var:ident ($ty:ty)),+ $(,)? }) => {
        $(
            impl ::core::convert::From<$ty> for $name {
                fn from(value: $ty) -> Self {
                    $name::$var(value)
                }
            }

            #[allow(clippy::wildcard_enum_match_arm)]
            impl $crate::typestate::FromMailbox<$name> for $ty {
                fn from_mailbox(msg: $name) -> ::core::result::Result<$ty, $name> {
                    match msg {
                        $name::$var(value) => ::core::result::Result::Ok(value),
                        other => ::core::result::Result::Err(other),
                    }
                }
            }
        )+
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! define_messages_emit {
    (
        attrs = $attrs:tt
        vis = $vis:vis
        name = $name:ident
        body = [
            $(
                $(#[$var_attr:meta])*
                $var:ident
                $( { $($named:tt)* } )?
                $( ( $($tuple:tt)* ) )?
            ),+ $(,)?
        ]
    ) => {
        $(
            $crate::define_messages_struct! {
                $attrs
                $(#[$var_attr])*
                $vis $var $( { $($named)* } )? $( ( $($tuple)* ) )?
            }
        )+

        $crate::define_messages_apply! { $attrs
            $vis enum $name {
                $($var($var),)+
            }
        }

        $crate::define_mailbox_conversions!($name { $($var ($var)),+ });

        $( $crate::impl_label!($var); )+

        impl $crate::typestate::MessageLabels for $name {
            fn labels() -> &'static [&'static str] {
                &[$(stringify!($var)),+]
            }

            fn label(&self) -> &'static str {
                match self {
                    $(Self::$var(_) => stringify!($var),)+
                }
            }
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! define_messages_apply {
    ([$($attr:tt)*] $($item:tt)*) => {
        $($attr)*
        $($item)*
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! define_messages_copy_derives {
    ([] $($out:tt)*) => {
        $($out)*
    };
    ([#[doc $($inner:tt)*] $($rest:tt)*] $($out:tt)*) => {
        $crate::define_messages_copy_derives! { [$($rest)*] $($out)* }
    };
    ([#[$attr:meta] $($rest:tt)*] $($out:tt)*) => {
        $crate::define_messages_copy_derives! { [$($rest)*] #[$attr] $($out)* }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! define_messages_struct {
    ($attrs:tt $(#[$var_attr:meta])* $vis:vis $name:ident { $($(#[$fattr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        $crate::define_messages_copy_derives! {
            $attrs
            $(#[$var_attr])*
            $vis struct $name {
                $($(#[$fattr])* pub $field: $ty,)*
            }
        }
    };
    ($attrs:tt $(#[$var_attr:meta])* $vis:vis $name:ident ( $($(#[$tattr:meta])* $ty:ty),* $(,)? )) => {
        $crate::define_messages_copy_derives! {
            $attrs
            $(#[$var_attr])*
            $vis struct $name($($(#[$tattr])* pub $ty,)*);
        }
    };
    ($attrs:tt $(#[$var_attr:meta])* $vis:vis $name:ident) => {
        $crate::define_messages_copy_derives! {
            $attrs
            $(#[$var_attr])*
            $vis struct $name;
        }
    };
}

/// Declare the remainder after `$from` receives `$in`.
///
/// Grouped form builds an input enum and [`convert_input`](crate::typestate::State::convert_input):
///
/// ```ignore
/// on_receive!(Idle as IdleIn {
///     RequestRange => {
///         Send<ToPeer, StartBatch> => Streaming
///         | Send<ToPeer, NoBlocks> => Idle
///         | Repeat<SendAny<ToSelf>>
///     }
///     ClientDone => { Done }
/// });
/// ```
///
/// `|` *before* `=> State` is parallel composition: every branch must be
/// discharged, then the single next state is taken. `|` *between*
/// `=> State` groups is choice of next state.
///
/// Single-input form only implements [`OnReceive`](crate::typestate::OnReceive)
/// (used for type-level descriptions). Grouped form also implements
/// [`DescribeReceives`](crate::typestate::DescribeReceives). Terminals that
/// receive nothing use the empty body: `on_receive!(Done as DoneIn {});`.
#[macro_export]
macro_rules! on_receive {
    ($from:ident as $inputs:ident { $($body:tt)* }) => {
        $crate::typestate_on_receive_body!($from, $inputs, [], $($body)*);
    };
    ($from:ty, $in:ty => $($then:tt)*) => {
        impl $crate::typestate::OnReceive<$in> for $from {
            type Then = $crate::typestate_par!($($then)*);
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_on_receive_body {
    ($from:ident, $inputs:ident, [$($done:tt)*], $in:ident => { $($then:tt)* } $($rest:tt)*) => {
        $crate::typestate_on_receive_body!($from, $inputs, [$($done)* [$in, $($then)*]], $($rest)*);
    };
    ($from:ident, $inputs:ident, [$([$in:ident, $($then:tt)*])*] $(,)?) => {
        #[allow(dead_code, non_camel_case_types)]
        #[derive(Debug, Clone, PartialEq, Eq)]
        enum $inputs {
            $($in($in),)*
        }

        impl<M> $crate::typestate::ExtractInput<M> for $inputs
        where
            $($in: $crate::typestate::FromMailbox<M>,)*
        {
            fn extract(msg: M) -> ::core::result::Result<Self, M> {
                $crate::typestate_extract!(msg, $inputs, $($in),*)
            }
        }

        $(
            impl $crate::typestate::OnReceive<$in> for $from {
                type Then = $crate::typestate_par!($($then)*);
            }
        )*

        impl $crate::typestate::DescribeReceives for $from {
            fn describe_receives() -> ::std::collections::BTreeMap<
                $crate::typestate::InputName,
                $crate::typestate::RemainderAst,
            > {
                ::std::collections::BTreeMap::from([
                    $(
                        (
                            stringify!($in),
                            <<$from as $crate::typestate::OnReceive<$in>>::Then as $crate::typestate::DescribeAst>::describe_ast(),
                        ),
                    )*
                ])
            }
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_extract {
    ($msg:ident, $enum:ident, ) => {
        ::core::result::Result::Err($msg)
    };
    ($msg:ident, $enum:ident, $in:ident) => {
        match <$in as $crate::typestate::FromMailbox<_>>::from_mailbox($msg) {
            ::core::result::Result::Ok(value) => ::core::result::Result::Ok($enum::$in(value)),
            ::core::result::Result::Err(msg) => ::core::result::Result::Err(msg),
        }
    };
    ($msg:ident, $enum:ident, $in:ident, $($rest:ident),+) => {
        match <$in as $crate::typestate::FromMailbox<_>>::from_mailbox($msg) {
            ::core::result::Result::Ok(value) => ::core::result::Result::Ok($enum::$in(value)),
            ::core::result::Result::Err(msg) => $crate::typestate_extract!(msg, $enum, $($rest),+),
        }
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_par {
    ($s:ident) => {
        $crate::typestate::Choice<(
            $crate::typestate::Then<$crate::typestate::Par<()>, $s>,
        )>
    };
    ($($rest:tt)*) => {
        $crate::typestate_choice!(@go [] [] [] $($rest)*)
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_choice {
    (@go [ $($thens:ty),* ] [ $($seqs:tt)* ] [ $($cur:ty),* ] $ty:ty, $($rest:tt)*) => {
        $crate::typestate_choice!(@go [ $($thens),* ] [ $($seqs)* ] [ $($cur,)* $ty ] $($rest)*)
    };
    (@go [ $($thens:ty),* ] [ $($seqs:tt)* ] [ $($cur:ty),* ] $ty:ty | $($rest:tt)*) => {
        $crate::typestate_choice!(@go [ $($thens),* ] [ $($seqs)* [ $($cur,)* $ty ] ] [] $($rest)*)
    };
    (@go [ $($thens:ty),* ] [ $($seqs:tt)* ] [ $($cur:ty),* ] $ty:ty => $s:ident | $($rest:tt)*) => {
        $crate::typestate_choice!(@go
            [ $($thens,)* $crate::typestate::Then<
                $crate::typestate::Par<$crate::typestate_branches!([ $($seqs)* [ $($cur,)* $ty ] ])>,
                $s
            > ]
            [] [] $($rest)*)
    };
    (@go [ $($thens:ty),* ] [ $($seqs:tt)* ] [ $($cur:ty),* ] $ty:ty => $s:ident) => {
        $crate::typestate::Choice<
            $crate::typestate_tuple!(
                $($thens,)*
                $crate::typestate::Then<
                    $crate::typestate::Par<$crate::typestate_branches!([ $($seqs)* [ $($cur,)* $ty ] ])>,
                    $s
                >
            )
        >
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_branches {
    (@acc [ $($done:ty),* ]) => {
        $crate::typestate_tuple!($($done),*)
    };
    (@acc [ $($done:ty),* ] [ $($ty:ty),+ ] $($rest:tt)*) => {
        $crate::typestate_branches!(@acc
            [ $($done,)* $crate::typestate_seq!($($ty),+) ]
            $($rest)*)
    };
    ([ $($x:tt)* ]) => {
        $crate::typestate_branches!(@acc [] $($x)*)
    };
}

#[macro_export]
#[doc(hidden)]
macro_rules! typestate_seq {
    ($($e:ty),+) => {
        $crate::typestate_tuple!($($e),+)
    };
}

/// Build a tuple of at most 10 types (`()` if empty, 1-tuples with a trailing comma).
#[macro_export]
#[doc(hidden)]
macro_rules! typestate_tuple {
    () => {
        ()
    };
    ($t0:ty) => {
        ($t0,)
    };
    ($t0:ty, $t1:ty) => {
        ($t0, $t1)
    };
    ($t0:ty, $t1:ty, $t2:ty) => {
        ($t0, $t1, $t2)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty) => {
        ($t0, $t1, $t2, $t3)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty) => {
        ($t0, $t1, $t2, $t3, $t4)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty, $t5:ty) => {
        ($t0, $t1, $t2, $t3, $t4, $t5)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty, $t5:ty, $t6:ty) => {
        ($t0, $t1, $t2, $t3, $t4, $t5, $t6)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty, $t5:ty, $t6:ty, $t7:ty) => {
        ($t0, $t1, $t2, $t3, $t4, $t5, $t6, $t7)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty, $t5:ty, $t6:ty, $t7:ty, $t8:ty) => {
        ($t0, $t1, $t2, $t3, $t4, $t5, $t6, $t7, $t8)
    };
    ($t0:ty, $t1:ty, $t2:ty, $t3:ty, $t4:ty, $t5:ty, $t6:ty, $t7:ty, $t8:ty, $t9:ty) => {
        ($t0, $t1, $t2, $t3, $t4, $t5, $t6, $t7, $t8, $t9)
    };
    ($($t:ty),+ $(,)?) => {
        compile_error!("typestate remainders support at most 10 elements in a sequence, parallel, or choice")
    };
}

/// Compile-time dump of a session's pretty remainder.
///
/// Infers `Rem` from the value (so it works when that type is unnameable) and
/// const-evaluates [`ConstDesc::TEXT`](crate::typestate::ConstDesc::TEXT), which
/// panics. rustc reports that panic as E0080 with the remainder string:
///
/// ```ignore
/// let rem_dump = streaming;
/// reveal_remainder!(rem_dump);
/// // error[E0080]: evaluation panicked: Send<ToMux, WantNext> => Streaming
/// ```
///
/// This is the substitute for `const { panic!("{}", <streaming.type>::REMAINDER) }`.
#[macro_export]
macro_rules! reveal_remainder {
    ($s:expr) => {
        fn reveal<M, Rem: $crate::typestate::ConstDesc>(s: &Session<M, Rem>)
        where
            [(); $crate::typestate::remainder_ctfe_panic::<Rem>()]:,
        {
        }
        reveal(&$s);
    };
}

/// `Repeat` of a sequence: `star!(Send<A, T>, Send<B, U>)`.
#[macro_export]
macro_rules! star {
    ($($e:ty),+) => {
        $crate::typestate::Repeat<$crate::typestate_seq!($($e),+)>
    };
}

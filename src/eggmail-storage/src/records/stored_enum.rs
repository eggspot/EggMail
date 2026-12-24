macro_rules! stored_enum {
    ($name:ident { $($variant:ident = $number:literal => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($variant = $number),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn number(self) -> i64 {
                self as i64
            }

            pub fn of_number(number: i64) -> Option<Self> {
                match number {
                    $($number => Some(Self::$variant),)+
                    _ => None,
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn all_names() -> String {
                Self::ALL.iter().map(|one| one.name()).collect::<Vec<_>>().join(", ")
            }

            pub fn of_name(name: &str) -> Option<Self> {
                match name {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl crate::records::StoredEnum for $name {
            fn of_stored(number: i64) -> Option<Self> {
                Self::of_number(number)
            }
        }

        impl From<$name> for crate::engine::Value<'_> {
            fn from(value: $name) -> Self {
                Self::Int(value.number())
            }
        }
    };
}

pub(crate) use stored_enum;

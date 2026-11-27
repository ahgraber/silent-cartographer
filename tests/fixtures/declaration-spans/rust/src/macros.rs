macro_rules! check_one {
    ($(#[$meta:meta])* $name:ident, $value:expr) => {
        $(#[$meta])*
        #[test]
        fn $name() {
            assert!(crate::model::check($value));
        }
    };
}

check_one!(first_check, 1);
check_one!(second_check, 2);

check_one!(
    /// Checks the third value.
    third_check,
    3
);

/// Documents the invocation, not the generated function.
check_one!(fourth_check, 4);

macro_rules! make_pair {
    ($low:ident, $high:ident) => {
        pub fn $low() -> u8 {
            crate::model::LIMIT
        }

        pub fn $high() -> u8 {
            crate::model::LIMIT + 1
        }
    };
}

make_pair!(low, high);

check_one!(called_check, crate::model::check(1) as u8);

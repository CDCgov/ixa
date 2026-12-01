/// Use this to define a unique type which will be used as a key to retrieve
/// an independent rng instance when calling `Context::get_rng`.
#[macro_export]
macro_rules! define_rng {
    ($random_id:ident) => {
        #[derive(Copy, Clone)]
        struct $random_id;

        impl $crate::random::RngId for $random_id {
            type RngType = $crate::rand::rngs::SmallRng;

            fn get_name() -> &'static str {
                stringify!($random_id)
            }

            fn id() -> usize {
                static INDEX: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(usize::MAX);

                let index = INDEX.load(std::sync::atomic::Ordering::Relaxed);
                if index != usize::MAX {
                    return index;
                }
                $crate::random::initialize_rng_id::<Self>(&INDEX)
            }
        }

        // This ensures that you can't define two RngIds with the same name
        $crate::paste::paste! {
            #[doc(hidden)]
            #[no_mangle]
            #[allow(non_upper_case_globals)]
            pub static [<rng_name_duplication_guard_ $random_id>]: () = ();

            $crate::ctor::declarative::ctor! {
                #[ctor(unsafe)]
                fn [<_register_rng_ $random_id:snake>]() {
                    $crate::random::register_rng::<$random_id>();
                }
            }
        }
    };
}

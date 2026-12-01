use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use ixa::prelude::*;
use ixa::rand::distr::weighted::WeightedIndex;
use ixa::rand::Rng;

define_rng!(BenchRngA);
define_rng!(BenchRngB);

const DRAWS: usize = 1000;

fn bench_random(c: &mut Criterion) {
    let mut context = Context::new();
    context.init_random(42);

    let mut rng_group = c.benchmark_group("random_lookup");

    rng_group.bench_function("single_rng_1000", |b| {
        b.iter(|| {
            let mut acc = 0u64;
            for _ in 0..DRAWS {
                acc ^= context.sample(BenchRngA, Rng::next_u64);
            }
            black_box(acc)
        });
    });

    // Not comparable with `single_rng_1000`: the CPU overlaps draws from two separate
    // generators, so this is about twice as fast whatever the lookup costs.
    rng_group.bench_function("alternating_two_rngs_1000", |b| {
        b.iter(|| {
            let mut acc = 0u64;
            for _ in 0..(DRAWS / 2) {
                acc ^= context.sample(BenchRngA, Rng::next_u64);
                acc ^= context.sample(BenchRngB, Rng::next_u64);
            }
            black_box(acc)
        });
    });

    rng_group.finish();

    let mut weighted_group = c.benchmark_group("sample_weighted");
    for size in [4usize, 16, 100] {
        let weights: Vec<f64> = (1..=size).map(|i| i as f64).collect();

        weighted_group.bench_with_input(
            BenchmarkId::new("sample_weighted", size),
            &weights,
            |b, w| {
                b.iter(|| black_box(context.sample_weighted(BenchRngA, black_box(w))));
            },
        );

        weighted_group.bench_with_input(
            BenchmarkId::new("weighted_index", size),
            &weights,
            |b, w| {
                b.iter(|| {
                    let index = WeightedIndex::new(black_box(w)).unwrap();
                    black_box(context.sample_distr(BenchRngA, index))
                });
            },
        );
    }
    weighted_group.finish();
}

criterion_group!(benches, bench_random);
criterion_main!(benches);

# Benchmarking

Ixa's benchmark harness lives in the `ixa-bench` package. The current benchmark
tasks are defined in the top-level `mise.toml`; prefer those tasks over direct
`cargo` commands when running routine benchmarks.

## Setup

Install and activate mise, then trust the repository configuration:

```sh
curl https://mise.run | sh
cd ixa
mise trust mise.toml
```

The tools the benchmarks need, including `hyperfine`, are declared in
`mise.toml` and installed with `mise install`. If you run a Hyperfine binary
outside of mise, make sure `hyperfine` is on your `PATH`.

You can list the available tasks with:

```sh
mise tasks
```

## Running Benchmarks

Run all benchmark suites:

```sh
mise run bench
```

This runs the Hyperfine suite first and then the Criterion suite.

## Hyperfine Benchmarks

Hyperfine benchmarks are registered in `ixa-bench/src` with the
`hyperfine_group!` macro. The current reference SIR comparison is the
`large_sir` group, which compares:

- `baseline`: static reference implementation without Ixa, homogeneous mixing
- `baseline_households`: static reference implementation without Ixa, with 50%
  of contacts drawn from the infectious person's household
- `entities`: equivalent Ixa implementation, homogeneous mixing (no household
  structure)
- `households`: the same Ixa implementation, with 50% of contacts drawn from
  the infectious person's household via an `IndexableMap` lookup

Run all Hyperfine groups:

```sh
mise run bench:hyperfine
```

Run only the `large_sir` group:

```sh
mise run bench:hyperfine large_sir
```

Extra arguments are passed to the `hyperfine` binary, which defaults to
`--warmup 3` and `--runs 50`:

```sh
mise run bench:hyperfine large_sir --runs 10
```

Run a quick one-pass smoke test of the Hyperfine harness (this is
`bench:hyperfine` with `--warmup=0 --runs=1`):

```sh
mise run test:hyperfine
```

The `bench:hyperfine` task builds the benchmark binaries first through the
`build:hyperfine` task, then runs `target/release/hyperfine`.

If you need to run one Hyperfine benchmark directly, use the `run_bench` binary:

```sh
cargo run --bin run_bench -p ixa-bench --release -- --group large_sir --bench baseline
cargo run --bin run_bench -p ixa-bench --release -- --group large_sir --bench baseline_households
cargo run --bin run_bench -p ixa-bench --release -- --group large_sir --bench entities
cargo run --bin run_bench -p ixa-bench --release -- --group large_sir --bench households
```

## Criterion Benchmarks

Run all Criterion benchmarks:

```sh
mise run bench:criterion
```

The optional argument is a benchmark name filter, not a target name. Only
benchmarks whose ID contains the given string are run, across all targets:

```sh
mise run bench:criterion sample_entity
```

Refer to `ixa-bench/Cargo.toml` for the complete list of Criterion benchmark
targets. To run a whole target by name, which the mise tasks do not support, use
`cargo bench` directly:

```sh
cargo bench -p ixa-bench --bench sample_entity_scaling
```

The `sample_entity_scaling` target prints a scaling summary for `sample_entity`
cases, including whole-population sampling, indexed single-property sampling,
indexed multi-property sampling, and unindexed single-property sampling. It also
prints a sentinel-relative summary for whole-population sampling.

The `algorithms` target can additionally compare alternative algorithms that Ixa
does not use. Enable them with the `alternative_algorithm_benches` feature:

```sh
cargo bench -p ixa-bench --features alternative_algorithm_benches --bench algorithms
```

## Criterion Baselines

The baseline tasks take two positional arguments: an optional benchmark name
filter followed by the baseline name. Because the filter comes first, pass an
empty string (`''`) to use no filter.

Create a Criterion baseline for all benchmarks:

```sh
mise run bench:create '' main
```

Create a baseline for benchmarks matching a filter:

```sh
mise run bench:create sample_entity main
```

Compare against a saved baseline:

```sh
mise run bench:compare '' main
```

Compare benchmarks matching a filter against a saved baseline:

```sh
mise run bench:compare sample_entity main
```

The `bench:compare` task runs `cargo bench` with the selected baseline and then
runs the `check_criterion_regressions` utility, which summarizes the regressions,
improvements, and unchanged benchmarks from Criterion's comparison output, and
lists any benchmarks that could not be compared (for example, new benchmarks or
a missing baseline).

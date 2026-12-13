# Benchmarks

Each directory here is a script directory with a `func main()`. Next to it,
`<name>.lua` is a Lua twin that does the same work.

```sh
cargo run --release -p tlang-cli -- bench bench           # every benchmark
cargo run --release -p tlang-cli -- bench bench maps      # names containing "maps"
cargo run --release -p tlang-cli -- bench --runs=11 bench # more runs, steadier medians
```

```
                   tlang              lua5.4              luajit
arith       291.6 ms ±1%    160.7 ms   1.82×     51.0 ms   5.72×
calls       118.0 ms ±2%     91.3 ms   1.29×     12.2 ms   9.63×
...
```

For each benchmark, `tlang bench`:

- loads and type checks the scripts once, then calls `main` once to warm up
  and N more times (5 by default), timing only the calls;
- does the same with the Lua twin under `lua5.4` and `luajit`, for each one
  that is installed;
- prints the median, half the range of the runs as `±`, and tlang's time
  as a multiple of each Lua's.

The ratio is the number to compare across machines and days. Absolute times
move with the CPU, its clock and whatever else is running. Lua times are
CPU time (`os.clock`) and tlang's are wall time; for single-threaded code
like this they agree.

## Adding a Benchmark

- A directory `bench/<name>/` with `main.tl` (and any other `.tl` files),
  declaring `extern func print(s str)`. A comment on the first line says
  what it measures.
- A twin `bench/<name>.lua` defining a global `function main()`.
- Each should print the same result, to show they did the same work;
  `tlang bench` warns when they differ. Print ints and strings: Lua writes
  floats differently.
- Size it to take 100 to 300 ms in tlang, long enough to time well, short
  enough to run often. `main` does all of its work, setup included, since
  everything in it is timed.

`cargo test` checks that every benchmark here type checks and has a twin.

# Spikes

Throwaway prototypes that answer one M0 question each, such as the CSR prototype (M0-20), the parser comparison (M0-21), and the scheduler comparison (M0-22).

- One directory per spike, e.g. `spikes/csr/`, with its own `Cargo.toml` or `package.json`.
- Spikes are excluded from the Cargo workspace and are never a dependency of anything in `crates/`.
- A spike ends by feeding a decision record or a study report. It is then frozen; it is not maintained or grown into production code.
- Production code reuses spike code only where a decision record names what is carried forward.

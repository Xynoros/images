# xynolog-gateway-nats

The gateway's signal plane on NATS: the implementation of
[`xynolog-gateway-signal`](../gateway-signal/README.md)'s `SignalPlane` and
`SharedTable` that every replica on one broker shares.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md), whose binary alone links it
(`scripts/check-dependency-boundaries.sh`). Nothing of the broker leaves it:
[`check-broker-boundary.mjs`](../../../scripts/check-broker-boundary.mjs)
holds that, of the gateway's code, only `src/lib.rs` here names the NATS client.

- **Frames** ride core subjects and are never stored. The subjects are private
  to this crate.
- **The shared tables** are JetStream key-value buckets, each with a lifetime
  for its entries.
- **A subscription is made** once the broker has answered that it holds it.

It has no tests of its own: the
[gateway's conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/gateway/README.md)
holds it, against a real `nats-server`.

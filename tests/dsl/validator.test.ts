import assert from "node:assert/strict";
import test from "node:test";
import { parse, validate, type RouterContext } from "../../src/dsl/index.js";

const context: RouterContext = {
  routerId: "r1",
  hostname: null,
  ipv4Forwarding: true,
  interfaces: [
    { name: "eth0", linkId: "a", address: "10.80.0.2", peerAddress: "10.80.0.1", prefixLength: 29 },
    { name: "eth1", linkId: "b", address: "192.168.1.2", peerAddress: "192.168.1.1", prefixLength: 30 },
  ],
  otherLinkNetworks: ["10.80.0.8/30"],
};

function errors(source: string, snapshot = context) {
  const parsed = parse(source);
  assert.equal(parsed.success, true);
  const result = validate(parsed.data, snapshot);
  assert.equal(result.success, false);
  return result.errors.map(({ code, line }) => [code, line]);
}

test("hostname length, character set and injected tokens", () => {
  for (const name of ["A", "1abc", "_a", "a.b", "a".repeat(32), "a;ls", "$(id)", "a\0b", "a　"]) {
    assert.deepEqual(errors("hostname " + name), [["INVALID_HOSTNAME", 1]], name);
  }
});

test("interface, CIDR and point-to-point constraints", () => {
  for (const [value, code] of [
    ["en0 10.80.0.2/29", "INVALID_INTERFACE"],
    ["eth2 10.80.0.2/29", "INTERFACE_NOT_FOUND"],
    ["eth0 256.80.0.2/29", "INVALID_IPV4"],
    ["eth0 10.80.0.02/29", "INVALID_IPV4"],
    ["eth0 10.80.0.2", "INVALID_CIDR"],
    ["eth0 10.80.0.2/0", "INVALID_CIDR"],
    ["eth0 10.80.0.2/31", "INVALID_CIDR"],
    ["eth0 10.80.0.2/029", "INVALID_CIDR"],
    ["eth0 10.80.0.2/29/1", "INVALID_CIDR"],
    ["eth0 8.8.8.8/29", "INVALID_ARGUMENT"],
    ["eth0 10.80.0.0/29", "INVALID_ARGUMENT"],
    ["eth0 10.80.0.7/29", "INVALID_ARGUMENT"],
    ["eth0 10.80.0.1/29", "INVALID_ARGUMENT"],
    ["eth0 10.80.0.2/30", "SUBNET_MISMATCH"],
    ["eth0 10.80.0.10/29", "SUBNET_MISMATCH"],
    ["eth1 192.168.1.1/30", "INVALID_ARGUMENT"],
    ["eth1 192.168.1.3/30", "INVALID_ARGUMENT"],
  ]) {
    assert.deepEqual(errors("address " + value), [[code, 1]], value);
  }
});

test("rejects exact or containing overlaps with other and adjacent links", () => {
  const source = "address eth0 10.80.0.3/29";
  for (const network of ["10.80.0.0/29", "10.80.0.0/24", "10.80.0.4/30"]) {
    assert.deepEqual(errors(source, { ...context, otherLinkNetworks: [network] }), [["SUBNET_OVERLAP", 1]]);
  }
  const other = { ...context.interfaces[1], address: "10.80.0.5", peerAddress: "10.80.0.6" };
  assert.deepEqual(errors(source, { ...context, interfaces: [context.interfaces[0], other] }), [
    ["SUBNET_OVERLAP", 1],
  ]);
});

test("duplicates are reported at the second occurrence, including default aliases", () => {
  assert.deepEqual(
    errors(
      [
        "hostname a",
        "hostname b",
        "forward off",
        "forward on",
        "address eth0 10.80.0.2/29",
        "address eth0 10.80.0.3/29",
        "default via 10.80.0.1",
        "route 0.0.0.0/0 via 192.168.1.1",
      ].join("\n"),
    ),
    [
      ["DUPLICATE_COMMAND", 2],
      ["DUPLICATE_COMMAND", 4],
      ["DUPLICATE_ADDRESS", 6],
      ["DUPLICATE_ROUTE", 8],
    ],
  );
});

test("invalid networks, connected routes and gateways are reported in source order", () => {
  assert.deepEqual(
    errors(
      [
        "default via 10.80.0.3",
        "hostname BAD",
        "address eth0 10.80.0.3/29",
        "default via 10.80.0.2",
        "default via 10.80.0.4",
        "default via 10.80.0.1;ls",
        "route 10.80.0.0/29 via 10.80.0.1",
        "route 10.80.0.9/30 via 10.80.0.1",
        "route 10.80.0.0/0 via 10.80.0.1",
        "route 10.80.0.0/33 via 10.80.0.1",
      ].join("\n"),
    ),
    [
      ["INVALID_GATEWAY", 1],
      ["INVALID_HOSTNAME", 2],
      ["UNREACHABLE_GATEWAY", 4],
      ["UNREACHABLE_GATEWAY", 5],
      ["INVALID_GATEWAY", 6],
      ["INVALID_NETWORK_ADDRESS", 7],
      ["INVALID_NETWORK_ADDRESS", 8],
      ["INVALID_NETWORK_ADDRESS", 9],
      ["INVALID_CIDR", 10],
    ],
  );
});

test("default counts toward the 64 route limit", () => {
  const lines = Array.from({ length: 64 }, (_, i) => `route 203.0.113.${i}/32 via 10.80.0.1`);
  const parsed = parse(lines.join("\n"));
  assert.equal(parsed.success, true);
  assert.equal(validate(parsed.data, context).success, true);
  assert.deepEqual(errors([...lines, "default via 10.80.0.1"].join("\n")), [["LIMIT_EXCEEDED", 65]]);
});

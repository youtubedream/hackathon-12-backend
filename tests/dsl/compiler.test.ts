import assert from "node:assert/strict";
import test from "node:test";
import { compile, type RouterContext } from "../../src/dsl/index.js";

const tokyo: RouterContext = {
  routerId: "r1",
  hostname: "old",
  ipv4Forwarding: false,
  interfaces: [
    { name: "eth0", linkId: "a", address: "10.80.0.2", peerAddress: "10.80.0.1", prefixLength: 30 },
    { name: "eth1", linkId: "b", address: "10.80.0.5", peerAddress: "10.80.0.6", prefixLength: 30 },
  ],
  otherLinkNetworks: ["10.80.0.8/30"],
};

test("Tokyo example compiles into complete router settings", () => {
  const source = `# Tokyo Router Configuration

hostname tokyo

address eth0 10.80.0.2/30
address eth1 10.80.0.5/30

forward on

route 10.80.0.8/30 via 10.80.0.6
default via 10.80.0.6`;
  assert.deepEqual(compile(source, tokyo), {
    success: true,
    data: {
      hostname: "tokyo",
      ipv4Forwarding: true,
      interfaces: { eth0: "10.80.0.2/30", eth1: "10.80.0.5/30" },
      routes: [
        { destination: "0.0.0.0/0", via: "10.80.0.6" },
        { destination: "10.80.0.8/30", via: "10.80.0.6" },
      ],
    },
  });
});

test("a /29 allows an IP change, command order is irrelevant and forwarding is independent", () => {
  const context = {
    ...tokyo,
    ipv4Forwarding: true,
    interfaces: [
      { ...tokyo.interfaces[0], prefixLength: 29 },
      { ...tokyo.interfaces[1], name: "lan", address: "172.16.0.1", peerAddress: "172.16.0.2" },
    ],
  };
  const before = structuredClone(context);
  const commands = [
    "route 192.168.0.1/32 via 10.80.0.1",
    "route 10.80.0.0/30 via 172.16.0.2",
    "route 10.80.0.0/16 via 10.80.0.1",
    "address eth0 10.80.0.3/29",
    "forward off",
  ];
  const result = compile(commands.join("\n"), context);
  assert.deepEqual(compile(commands.reverse().join("\n"), context), result);
  assert.deepEqual(context, before);
  assert.deepEqual(result, {
    success: true,
    data: {
      hostname: "old",
      ipv4Forwarding: false,
      interfaces: { eth0: "10.80.0.3/29", lan: "172.16.0.1/30" },
      routes: [
        { destination: "10.80.0.0/16", via: "10.80.0.1" },
        { destination: "10.80.0.0/30", via: "172.16.0.2" },
        { destination: "192.168.0.1/32", via: "10.80.0.1" },
      ],
    },
  });
});

test("omitted settings retain current values, no route statements yield an empty list", () => {
  for (const source of ["", "# comment only"]) {
    assert.deepEqual(compile(source, { ...tokyo, hostname: null }), {
      success: true,
      data: {
        hostname: "r1",
        ipv4Forwarding: false,
        interfaces: { eth0: "10.80.0.2/30", eth1: "10.80.0.5/30" },
        routes: [],
      },
    });
  }
  const name = "a1-_" + "x".repeat(27);
  assert.equal(compile("hostname " + name, tokyo).success, true);
});

test("syntax errors stop validation, neither phase returns partial data", () => {
  const source = "forward on\nhostname BAD";
  for (const [input, code, line] of [
    [source, "INVALID_HOSTNAME", 2],
    [source + "\nexec ls", "UNKNOWN_COMMAND", 3],
  ] as const) {
    const result = compile(input, tokyo);
    assert.equal(result.success, false);
    assert.ok(!("data" in result));
    assert.equal(result.errors.length, 1);
    assert.equal(result.errors[0].code, code);
    assert.equal(result.errors[0].line, line);
    assert.ok(result.errors[0].message);
  }
});

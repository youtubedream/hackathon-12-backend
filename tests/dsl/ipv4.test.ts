import assert from "node:assert/strict";
import test from "node:test";
import { formatIPv4, isPrivateIPv4, overlaps, parseCidr, parseIPv4 } from "../../src/dsl/ipv4.js";

function subnet(text: string) {
  const cidr = parseCidr(text);
  if (typeof cidr === "string") assert.fail(cidr);
  return cidr;
}

test("IPv4 octets must be canonical decimal integers", () => {
  for (const text of [
    "1.2.3",
    "1.2.3.4.5",
    "10.01.0.1",
    "1.2.3.256",
    "-1.0.0.0",
    "0x7f.0.0.1",
    "::1",
    "1.2.3.4 ",
  ]) {
    assert.equal(parseIPv4(text), null, text);
  }
  for (const text of ["0.0.0.0", "128.0.0.0", "192.168.2.3", "255.255.255.255"]) {
    const ip = parseIPv4(text);
    assert.ok(ip !== null);
    assert.equal(formatIPv4(ip), text);
  }
});

test("private IPv4 boundaries", () => {
  for (const text of ["10.0.0.0", "10.255.255.255", "172.16.0.0", "172.31.255.255", "192.168.255.255"]) {
    assert.equal(isPrivateIPv4(subnet(text + "/32").address), true, text);
  }
  for (const text of ["11.0.0.0", "127.0.0.1", "169.254.0.1", "172.15.255.255", "172.32.0.0", "192.169.0.0"]) {
    assert.equal(isPrivateIPv4(subnet(text + "/32").address), false, text);
  }
});

test("CIDR arithmetic covers unsigned /0 through /32, containment and adjacent networks", () => {
  const all = subnet("192.168.0.2/0");
  assert.equal(all.network, 0);
  assert.equal(all.broadcast, 0xffffffff);
  const last = subnet("255.255.255.255/32");
  assert.equal(last.network, 0xffffffff);
  assert.equal(last.broadcast, last.network);
  assert.ok(overlaps(last, all));
  const large = subnet("192.168.0.1/24");
  const small = subnet("192.168.0.254/30");
  assert.equal(formatIPv4(small.network), "192.168.0.252");
  assert.equal(formatIPv4(small.broadcast), "192.168.0.255");
  assert.ok(overlaps(large, small));
  assert.ok(overlaps(small, large));
  assert.ok(!overlaps(small, subnet("192.168.1.0/24")));
});

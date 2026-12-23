import assert from "node:assert/strict";
import test from "node:test";
import { parse } from "../../src/dsl/index.js";

function errors(source: string) {
  const result = parse(source);
  assert.equal(result.success, false);
  return result.errors.map(({ code, line }) => [code, line]);
}

test("parse keeps physical line numbers and expands default", () => {
  const source = [
    "# 東京",
    "\thostname \t tokyo # name",
    "",
    "address eth0 10.80.0.2/30",
    "forward on#comment",
    "route 10.80.0.8/30 via 10.80.0.6",
    "default via 10.80.0.6\t",
    "forward off",
  ];
  for (const newline of ["\n", "\r\n"]) {
    assert.deepEqual(parse(source.join(newline)), {
      success: true,
      data: [
        { type: "hostname", value: "tokyo", line: 2 },
        { type: "address", interface: "eth0", cidr: "10.80.0.2/30", line: 4 },
        { type: "forward", enabled: true, line: 5 },
        { type: "route", destination: "10.80.0.8/30", via: "10.80.0.6", line: 6 },
        { type: "route", destination: "0.0.0.0/0", via: "10.80.0.6", line: 7 },
        { type: "forward", enabled: false, line: 8 },
      ],
    });
  }
});

test("collects one syntax error per invalid line", () => {
  assert.deepEqual(
    errors(
      [
        "Forward on",
        "hostname",
        "address eth0",
        "forward off extra",
        "route a b",
        "default via ip extra",
        "forward ON",
        "route a VIA b",
        "default to b",
        "forward on\rforward off",
        "　forward on",
        "forward on; echo hi",
      ].join("\n"),
    ),
    [
      ["UNKNOWN_COMMAND", 1],
      ["INVALID_ARGUMENT_COUNT", 2],
      ["INVALID_ARGUMENT_COUNT", 3],
      ["INVALID_ARGUMENT_COUNT", 4],
      ["INVALID_ARGUMENT_COUNT", 5],
      ["INVALID_ARGUMENT_COUNT", 6],
      ["INVALID_ARGUMENT", 7],
      ["INVALID_ARGUMENT", 8],
      ["INVALID_ARGUMENT", 9],
      ["INVALID_ARGUMENT", 10],
      ["UNKNOWN_COMMAND", 11],
      ["INVALID_ARGUMENT_COUNT", 12],
    ],
  );
});

test("16 KiB limit includes multibyte comments", () => {
  const exact = "#" + "雪".repeat(5461);
  assert.equal(parse(exact).success, true);
  assert.deepEqual(errors(exact + "x"), [["LIMIT_EXCEEDED", null]]);
});

test("256 lines include empty lines and comments but no phantom final line", () => {
  const exact = "#\r\n\r\n".repeat(128);
  assert.deepEqual(parse(exact), { success: true, data: [] });
  assert.deepEqual(errors(exact + "\n"), [["LIMIT_EXCEEDED", 257]]);
  assert.deepEqual(errors(exact + "forward on"), [["LIMIT_EXCEEDED", 257]]);
});

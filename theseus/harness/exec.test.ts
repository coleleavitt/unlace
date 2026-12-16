// bun test theseus/harness/exec.test.ts
import { expect, mock, test } from "bun:test";

mock.module("theseus", () => ({ run: async () => ({ ok: true, output: "" }) }));
const { sameOutput } = await import("./exec.ts");

const tolerance = { absolute: 1e-9 };

test("a sign takes a blank's place, at the start of a line too", () => {
  expect(sameOutput("x  1.0\n", "x +1.0\n", tolerance)).toBe(true);
  expect(sameOutput(" 1.0\n", "+1.0\n", tolerance)).toBe(true);
  expect(sameOutput("+1.0\n", " 1.0\n", tolerance)).toBe(true);
  expect(sameOutput(" 0.00\n", "-0.00\n", tolerance)).toBe(true);
});

test("a sign that changes the value still differs", () => {
  expect(sameOutput(" 1.0\n", "-1.0\n", tolerance)).toBe(false);
  expect(sameOutput("a1.0\n", "+1.0\n", tolerance)).toBe(false);
  expect(sameOutput(" 1.0\n", "+1.0\n")).toBe(false);
});

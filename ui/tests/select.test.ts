import assert from "node:assert/strict";
import { test } from "node:test";
import { placed, press, search } from "../src/listbox.ts";

const labels = ["All categories", "Magic", "Management", "Mobs", "Storage"];
const closed = { open: false, active: -1 };
const at = (active: number) => ({ open: true, active });
const key = (name: string, where = at(2), typed = "", more = {}) => press({ key: name, ...more }, where, labels, 1, typed);

test("a closed list opens at the chosen entry", () => {
  for (const name of ["ArrowDown", "ArrowUp", "Enter", " "]) assert.deepEqual(key(name, closed), at(1), name);
  assert.deepEqual(key("ArrowDown", closed, "", { altKey: true }), at(1));
  assert.deepEqual(key("Home", closed), at(0));
  assert.deepEqual(key("End", closed), at(4));
  // Nothing chosen yet.
  assert.deepEqual(press({ key: "Enter" }, closed, labels, -1), at(0));
});

test("a closed list leaves the other keys alone", () => {
  for (const name of ["Tab", "Escape", "PageDown", "Shift", "F5"]) assert.equal(key(name, closed), null, name);
  assert.equal(key("m", closed, "", { ctrlKey: true }), null);
  assert.equal(key("m", at(2), "", { metaKey: true }), null);
});

test("arrows, pages, Home and End move and stop at the ends", () => {
  assert.deepEqual(key("ArrowDown"), at(3));
  assert.deepEqual(key("ArrowUp"), at(1));
  assert.deepEqual(key("ArrowDown", at(4)), at(4));
  assert.deepEqual(key("ArrowUp", at(0)), at(0));
  assert.deepEqual(key("PageDown"), at(4));
  assert.deepEqual(key("PageUp"), at(0));
  assert.deepEqual(key("Home"), at(0));
  assert.deepEqual(key("End"), at(4));
});

test("Enter, Space, Tab and Alt+Up choose, Escape does not", () => {
  const chosen = { open: false, active: 2, choose: true };
  for (const name of ["Enter", " ", "Tab"]) assert.deepEqual(key(name), chosen, name);
  assert.deepEqual(key("ArrowUp", at(2), "", { altKey: true }), chosen);
  assert.deepEqual(key("Escape"), { open: false, active: 2 });
});

test("typing finds an entry, open or closed", () => {
  assert.deepEqual(key("s", closed), { open: true, active: 4, typed: "s" });
  assert.deepEqual(key("o", at(1), "m"), { open: true, active: 3, typed: "mo" });
  // Nothing begins with it: stay.
  assert.deepEqual(key("x"), { open: true, active: 2, typed: "x" });
  assert.deepEqual(key("x", closed), { open: true, active: 1, typed: "x" });
  // A space inside a word is part of it.
  assert.deepEqual(key(" ", at(0), "all"), { open: true, active: 0, typed: "all " });
});

test("one letter walks through its entries, more letters narrow down", () => {
  assert.equal(search(labels, "m", 0), 1);
  assert.equal(search(labels, "m", 1), 2);
  assert.equal(search(labels, "mm", 2), 3);
  assert.equal(search(labels, "M", 3), 1);
  assert.equal(search(labels, "man", 1), 2);
  assert.equal(search(labels, "ma", 2), 2);
  assert.equal(search(labels, "mx", 1), -1);
  assert.equal(search([], "m", 0), -1);
});

test("the list opens where there is room and stays in the window", () => {
  const view = { width: 400, height: 800 };
  const button = (top: number, left = 20) => ({ top, bottom: top + 40, left, width: 160 });
  assert.deepEqual(placed(button(100), { width: 120, height: 300 }, view), { up: false, top: 146, left: 20, width: 160, height: 300 });
  assert.deepEqual(placed(button(700), { width: 200, height: 300 }, view), { up: true, top: 394, left: 20, width: 200, height: 300 });
  // Fits nowhere: the side with more room, and it scrolls.
  assert.deepEqual(placed(button(300), { width: 200, height: 900 }, view), { up: false, top: 346, left: 20, width: 200, height: 446 });
  // Near the right edge, over it, and wider than the window.
  assert.equal(placed(button(100, 220), { width: 200, height: 100 }, view).left, 180);
  assert.equal(placed(button(100, 300), { width: 200, height: 100 }, view).left, 192);
  assert.deepEqual(placed(button(100, 300), { width: 900, height: 100 }, view), { up: false, top: 146, left: 8, width: 384, height: 100 });
});

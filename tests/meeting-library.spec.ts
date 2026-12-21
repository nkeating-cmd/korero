import { test, expect } from "@playwright/test";
import {
  argsOf,
  callMeeting,
  importedMeeting,
  installTauriMock,
  invoked,
} from "./support/tauriMock";

/**
 * Kōrero 1.59: the meeting library is not rewritten by looking at it, a deletion
 * reaches the copies, and a damaged library has a way out. The rules on disk are
 * proved by the Rust tests in meeting_library.rs.
 */

test("opening Meetings writes nothing", async ({ page }) => {
  await installTauriMock(page, [callMeeting(), importedMeeting()]);
  await page.goto("/");
  await page.getByText("Meetings", { exact: true }).first().click();
  await page.getByRole("button", { name: "Budget call (fixture)" }).click();
  // Autosave runs 500 ms after a change.
  await page.waitForTimeout(1500);
  // Leaving the page is the other moment that saves.
  await page.getByText("Today", { exact: true }).first().click();
  await page.waitForTimeout(300);
  const calls = await invoked(page);
  expect(calls).toContain("meetings_store_load");
  expect(calls).not.toContain("meetings_store_save");
});

test("a damaged library says so and can be set aside", async ({ page }) => {
  await installTauriMock(page, [], {
    meetings_store_load: { __reject: "The meetings file is damaged: it is blank." },
  });
  await page.goto("/");
  await page.getByText("Meetings", { exact: true }).first().click();
  const banner = page.getByRole("alert").filter({ hasText: "read your saved meetings" });
  await expect(banner).toBeVisible();
  expect(await invoked(page)).not.toContain("meetings_store_save");
  await banner.getByRole("button", { name: "Start with an empty library" }).click();
  expect(await invoked(page)).not.toContain("meetings_store_set_aside");
  await page.getByRole("button", { name: "Start empty" }).click();
  await expect
    .poll(async () => (await invoked(page)).filter((c) => c === "meetings_store_load").length)
    .toBeGreaterThan(1);
  expect(await invoked(page)).toContain("meetings_store_set_aside");
});

test("a library that is only locked can't be set aside", async ({ page }) => {
  await installTauriMock(page, [], {
    meetings_store_load: { __reject: "Failed to read meetings store: in use" },
  });
  await page.goto("/");
  await page.getByText("Meetings", { exact: true }).first().click();
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Start with an empty library" })).toHaveCount(0);
});

test("deleting a meeting removes it from the copies too", async ({ page }) => {
  const m = callMeeting() as { id: string };
  await installTauriMock(page, [m, importedMeeting()]);
  await page.goto("/");
  await page.getByText("Meetings", { exact: true }).first().click();
  await page.getByRole("button", { name: "Budget call (fixture)" }).click();
  await page.getByRole("button", { name: "Delete meeting" }).first().click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect.poll(() => argsOf(page, "meetings_store_forget")).toEqual({ id: m.id });
});

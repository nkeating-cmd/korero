import { test, expect, type Page } from "@playwright/test";
import { installTauriMock } from "./support/tauriMock";

/**
 * Kōrero 1.56: Settings → Appearance. Runs the real frontend against the
 * stand-in backend. The look is stored in localStorage, so each test seeds
 * it before the page loads.
 */

const html = (page: Page, attr: string) =>
  page.evaluate((a) => document.documentElement.getAttribute(a), attr);
const stored = (page: Page, key: string) =>
  page.evaluate((k) => localStorage.getItem(k), key);

const openAppearance = async (page: Page) => {
  await page.getByRole("button", { name: "Appearance", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Appearance", level: 1 }),
  ).toBeVisible();
};

test.describe("Appearance", () => {
  let errors: string[];
  test.beforeEach(({ page }) => {
    errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
  });
  test.afterEach(() => {
    expect(errors, "uncaught errors on the page").toEqual([]);
  });

  test("a background picked in 1.55 carries over, and Advanced no longer has it", async ({
    page,
  }) => {
    await page.addInitScript(() => {
      if (!sessionStorage.getItem("seeded")) {
        sessionStorage.setItem("seeded", "1");
        localStorage.clear();
        localStorage.setItem("korero.background", "aurora");
      }
    });
    await installTauriMock(page, []);
    await page.goto("/");
    expect(await html(page, "data-bg")).toBe("aurora");
    // Nothing else was set, so the rest is the default look.
    expect(await html(page, "data-theme")).toBe("dark");
    expect(await html(page, "data-material")).toBe("solid");
    expect(await html(page, "data-neon")).toBe("on");

    await page.getByText("Advanced", { exact: true }).first().click();
    await expect(page.getByText("Your email addresses")).toBeVisible();
    await expect(page.getByText("Background", { exact: true })).toHaveCount(0);

    await openAppearance(page);
    const bgGroup = page.getByRole("radiogroup", { name: "Background" });
    await expect(
      bgGroup.getByRole("radio", { name: "Aurora" }),
    ).toHaveAttribute("aria-checked", "true");
  });

  test("light, dark and system modes apply at once and are remembered", async ({
    page,
  }) => {
    await page.addInitScript(() => {
      if (!sessionStorage.getItem("seeded")) {
        sessionStorage.setItem("seeded", "1");
        localStorage.clear();
      }
    });
    await page.emulateMedia({ colorScheme: "dark" });
    await installTauriMock(page, []);
    await page.goto("/");
    await openAppearance(page);
    const mode = page.getByRole("radiogroup", { name: "Mode" });

    await mode.getByRole("radio", { name: /^Light/ }).click();
    expect(await html(page, "data-theme")).toBe("light");
    expect(await stored(page, "korero.theme")).toBe("light");
    const ground = await page.evaluate(() =>
      getComputedStyle(document.documentElement)
        .getPropertyValue("--kx-ground")
        .trim(),
    );
    expect(ground).toBe("#f3f3f6");

    // System follows Windows, and keeps following it.
    await mode.getByRole("radio", { name: /^System/ }).click();
    expect(await html(page, "data-theme")).toBe("dark");
    await page.emulateMedia({ colorScheme: "light" });
    await expect.poll(() => html(page, "data-theme")).toBe("light");
    await expect(
      mode.getByText("Windows is Light right now", { exact: true }),
    ).toBeVisible();

    // Arrow keys move through the choices like any radio group.
    await mode.getByRole("radio", { name: /^System/ }).focus();
    await page.keyboard.press("ArrowLeft");
    expect(await stored(page, "korero.theme")).toBe("light");

    await page.reload();
    expect(await html(page, "data-theme")).toBe("light");
  });

  test("glass, neon edges and reset", async ({ page }) => {
    await page.addInitScript(() => {
      if (!sessionStorage.getItem("seeded")) {
        sessionStorage.setItem("seeded", "1");
        localStorage.clear();
      }
    });
    await installTauriMock(page, []);
    await page.goto("/");
    await openAppearance(page);

    await page
      .getByRole("radiogroup", { name: "Surfaces" })
      .getByRole("radio", { name: /^Liquid glass/ })
      .click();
    expect(await html(page, "data-material")).toBe("glass");
    // Glass over Plain says it has nothing to frost.
    await expect(page.getByText(/shows best over a background/)).toBeVisible();
    await page
      .getByRole("radiogroup", { name: "Background" })
      .getByRole("radio", { name: "Midnight" })
      .click();
    await expect(page.getByText(/shows best over a background/)).toHaveCount(0);

    await page.locator('label:has(input[type="checkbox"])').click();
    expect(await html(page, "data-neon")).toBe("off");
    expect(await stored(page, "korero.neon")).toBe("0");

    await page
      .getByRole("button", { name: "Back to the default look" })
      .click();
    expect(await html(page, "data-theme")).toBe("dark");
    expect(await html(page, "data-bg")).toBeNull();
    expect(await html(page, "data-material")).toBe("solid");
    expect(await html(page, "data-neon")).toBe("on");
    expect(await stored(page, "korero.background")).toBe("plain");
  });
});

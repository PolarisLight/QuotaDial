import { invoke } from "@tauri-apps/api/core";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { ProviderPreview } from "./ProviderPreview";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("uses native snapshots in live mode and does not substitute example percentages", async () => {
  vi.mocked(invoke).mockImplementation(async command => {
    if (command !== "read_provider_snapshots") return undefined;
    return {
      subscriptions: {
        antigravity: {
          observedAt: Date.now(),
          source: "desktop",
          groups: [
            { name: "Claude and GPT models", quotas: [{ id: "seven_day", remaining: 5, resetsAt: 0 }] },
            { name: "Gemini Models", quotas: [{ id: "seven_day", remaining: 27, resetsAt: 0 }] },
          ],
        },
      },
    };
  });
  render(<ProviderPreview compact={false} live overview />);
  const antigravity = await screen.findByRole("button", { name: /Antigravity 使用详情，一周 27%/ });
  expect(within(antigravity).getByText("已采集")).toBeVisible();
  fireEvent.click(antigravity);
  expect(within(screen.getByLabelText("模型组额度")).getAllByRole("group").map(group => group.getAttribute("aria-label")))
    .toEqual(["Gemini Models", "Claude and GPT models"]);
  expect(screen.getAllByText("27%", { exact: true })[0]).toBeVisible();
  expect(screen.getByText("暂无重置时间")).toBeVisible();
  expect(screen.getByRole("heading", { name: "Token 与额度趋势" })).toBeVisible();
  expect(screen.getByRole("heading", { name: "项目与会话" })).toBeVisible();
  expect(screen.getByText(/读取本机 Antigravity 会话|尚未找到本机 Antigravity 会话记录/)).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: /额度总览/ }));
  expect(screen.getByRole("button", { name: /Claude Code 使用详情，一周 —/ })).toBeVisible();
});

it.each([false, true])("opens the existing dashboard layout from a quota dial (compact %s)", compact => {
  render(<ProviderPreview compact={compact} />);
  const overview = screen.getByLabelText("各软件剩余额度");
  expect(within(overview).getAllByRole("button")).toHaveLength(3);

  const codex = screen.getByRole("button", { name: /Codex 使用详情，一周 46%/ });
  expect(codex).not.toHaveAccessibleName(/5 小时/);
  fireEvent.click(codex);
  expect(screen.queryByLabelText("各软件剩余额度")).not.toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Codex 使用详情" })).toBeVisible();
  expect(screen.getByRole("heading", { name: "项目与会话" })).toBeVisible();
  expect(screen.queryByRole("button", { name: "5 小时额度" })).not.toBeInTheDocument();

  fireEvent.click(screen.getByRole("button", { name: /额度总览/ }));
  const antigravity = screen.getByRole("button", { name: /Antigravity 使用详情，一周 58%，5 小时 84%/ });
  if (compact) expect(screen.queryByRole("region", { name: "Antigravity 模型组额度" })).not.toBeInTheDocument();
  fireEvent.click(antigravity);
  expect(screen.getByRole("heading", { name: "Antigravity 使用详情" })).toBeVisible();
  expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  const group = screen.getByRole("group", { name: "Claude / GPT" });
  fireEvent.click(within(group).getByRole("button", { name: /5 小时额度\s*32%/ }));
  expect(screen.getByRole("heading", { name: "5 小时额度" })).toBeVisible();
  expect(screen.getAllByText("32%", { exact: true })).toHaveLength(2);
});

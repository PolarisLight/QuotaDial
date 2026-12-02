import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { DEFAULT_APP_SETTINGS } from "../types/settings";
import { SettingsPage } from "./SettingsPage";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("SettingsPage", () => {
  afterEach(() => vi.useRealTimers());

  function SettingsHarness() {
    const [settings, setSettings] = useState(DEFAULT_APP_SETTINGS);
    const [open, setOpen] = useState(true);
    return open ? (
      <SettingsPage
        settings={settings}
        onBack={() => setOpen(false)}
        onSave={async value => setSettings(value)}
        manageSubscriptions
      />
    ) : (
      <button type="button" onClick={() => setOpen(true)}>
        重新打开设置
      </button>
    );
  }

  test("keeps Antigravity permissions behind an explicit desktop choice and action", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    vi.mocked(invoke).mockImplementation(async command => command === "subscription_statuses" ? {} : "已请求权限");
    try {
      render(<SettingsHarness />);
      const source = screen.getByLabelText("Antigravity 连接方式");
      fireEvent.change(source, { target: { value: "cli" } });
      expect(await screen.findByRole("button", { name: "安装 CLI" })).toBeVisible();
      expect(screen.queryByRole("button", { name: "授权并连接桌面版" })).toBeNull();
      fireEvent.change(source, { target: { value: "desktop" } });
      const authorize = await screen.findByRole("button", { name: "授权并连接桌面版" });
      expect(invoke).not.toHaveBeenCalledWith("open_subscription_login", expect.anything());
      fireEvent.click(authorize);
      expect(invoke).toHaveBeenCalledWith("open_subscription_login", { provider: "antigravity", action: "authorize" });
    } finally {
      platform.mockRestore();
      vi.unstubAllGlobals();
      vi.mocked(invoke).mockReset();
    }
  });

  test("starts the Claude web flow and offers Antigravity CLI connection actions on Windows", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    vi.mocked(invoke).mockImplementation(async command => command === "subscription_statuses" ? {} : "已打开登录");
    try {
      render(<SettingsHarness />);
      fireEvent.click(screen.getByRole("button", { name: /用 Claude 账号登录/ }));
      expect(invoke).toHaveBeenCalledWith("open_subscription_login", { provider: "claude", action: undefined });
      await screen.findByText("已打开登录");
      fireEvent.click(screen.getByRole("button", { name: "安装 CLI" }));
      expect(invoke).toHaveBeenCalledWith("open_subscription_login", { provider: "antigravity", action: "install" });
      await screen.findByText("已打开登录");
      fireEvent.click(screen.getByRole("button", { name: "通过 CLI 登录" }));
      expect(invoke).toHaveBeenCalledWith("open_subscription_login", { provider: "antigravity", action: undefined });
      await screen.findByText("已打开登录");
      fireEvent.click(screen.getByRole("button", { name: "检查连接" }));
      expect(invoke).toHaveBeenCalledWith("open_subscription_login", { provider: "antigravity", action: "check" });
      await screen.findByText("已打开登录");
    } finally {
      platform.mockRestore();
      vi.unstubAllGlobals();
      vi.mocked(invoke).mockReset();
    }
  });

  test("persists a startup toggle immediately without a separate save button", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsPage
        settings={DEFAULT_APP_SETTINGS}
        onBack={() => undefined}
        onSave={onSave}
      />,
    );

    fireEvent.click(screen.getByLabelText("开机启动"));

    await waitFor(() =>
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({ launchAtLogin: true }),
      ),
    );
    expect(screen.queryByRole("button", { name: "保存设置" })).toBeNull();
  });

  test("shows save confirmation only after a real save and then hides it", async () => {
    vi.useFakeTimers();
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <SettingsPage
        settings={DEFAULT_APP_SETTINGS}
        onBack={() => undefined}
        onSave={onSave}
      />,
    );
    expect(screen.queryByText("已保存")).toBeNull();
    fireEvent.change(screen.getByLabelText("月订阅价格"), {
      target: { value: "200" },
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ monthlySubscriptionUsd: 200 }),
    );
    expect(screen.getByText("已保存")).toBeVisible();

    act(() => vi.advanceTimersByTime(2_000));
    expect(screen.queryByText("已保存")).toBeNull();
  });

  test("keeps launch at login enabled after leaving and reopening settings", async () => {
    render(<SettingsHarness />);
    fireEvent.click(screen.getByLabelText("开机启动"));
    await waitFor(() =>
      expect(screen.getByText("已保存")).toBeVisible(),
    );
    fireEvent.click(screen.getByRole("button", { name: "返回概览" }));
    fireEvent.click(screen.getByRole("button", { name: "重新打开设置" }));
    expect(screen.getByLabelText("开机启动")).toBeChecked();
  });

  test("reverts the launch toggle when the system rejects the change", async () => {
    render(
      <SettingsPage
        settings={DEFAULT_APP_SETTINGS}
        onBack={() => undefined}
        onSave={async () => {
          throw new Error("无法写入登录项");
        }}
      />,
    );
    fireEvent.click(screen.getByLabelText("开机启动"));
    await waitFor(() =>
      expect(screen.getByText("保存失败：无法写入登录项")).toBeVisible(),
    );
    expect(screen.getByLabelText("开机启动")).not.toBeChecked();
  });

  test("keeps subscription changes after reopening settings", async () => {
    render(<SettingsHarness />);
    fireEvent.click(screen.getByRole("button", { name: "移除 Claude Code" }));
    await screen.findByText("已保存");
    fireEvent.click(screen.getByRole("button", { name: "添加订阅" }));
    fireEvent.change(screen.getByLabelText("订阅名称"), { target: { value: "DeepSeek API" } });
    fireEvent.change(screen.getByLabelText("剩余额度百分比"), { target: { value: "72" } });
    fireEvent.click(screen.getByRole("button", { name: "保存订阅" }));
    await waitFor(() => expect(screen.getByText("月度 · 剩余 72% · 手动更新")).toBeVisible());
    fireEvent.click(screen.getByRole("button", { name: "返回概览" }));
    fireEvent.click(screen.getByRole("button", { name: "重新打开设置" }));
    expect(screen.getByRole("button", { name: "添加 Claude Code" })).toBeVisible();
    expect(screen.getByRole("button", { name: "编辑 DeepSeek API" })).toBeVisible();
  });

  test("rejects a critical threshold above the warning threshold", () => {
    const onSave = vi.fn();
    render(
      <SettingsPage
        settings={DEFAULT_APP_SETTINGS}
        onBack={() => undefined}
        onSave={onSave}
      />,
    );
    fireEvent.change(screen.getByLabelText("紧急提醒阈值"), {
      target: { value: "30" },
    });
    expect(screen.getByText("紧急阈值必须低于提醒阈值")).toBeVisible();
    expect(onSave).not.toHaveBeenCalled();
  });
});

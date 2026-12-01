import { Atom, ChartDonut, Sparkle } from "@phosphor-icons/react";
import type { AppSettings, SubscriptionConnector } from "../types/settings";

export type WindowId = "five_hour" | "seven_day" | "daily" | "monthly";
export const quotaWindows = {
  five_hour: { label: "5 小时", minutes: 300 },
  seven_day: { label: "一周", minutes: 10080 },
  daily: { label: "每日", minutes: 1440 },
  monthly: { label: "月度", minutes: 43200 },
} satisfies Record<WindowId, { label: string; minutes: number }>;

export const subscriptionPresets: Record<SubscriptionConnector, { name: string; source: string; windows: readonly [WindowId, ...WindowId[]]; consoleUrl: string; api: boolean }> = {
  deepseek: { name: "DeepSeek API", source: "充值余额 · API", windows: ["monthly"],
    consoleUrl: "https://platform.deepseek.com/", api: true },
  minimax: { name: "MiniMax M Plan（国际）", source: "套餐额度 · API", windows: ["seven_day", "five_hour"],
    consoleUrl: "https://platform.minimax.io/console/plan", api: true },
  minimaxCn: { name: "MiniMax M Plan（中国）", source: "套餐额度 · API", windows: ["seven_day", "five_hour"],
    consoleUrl: "https://platform.minimaxi.com/user-center/payment/coding-plan", api: true },
  qwen: { name: "Qwen Coding Plan", source: "百炼控制台 · 手动额度", windows: ["five_hour"],
    consoleUrl: "https://bailian.console.aliyun.com/cn-beijing/subscription/coding-plan", api: false },
};

type Subscription = {
  id: SubscriptionId; name: string; icon: typeof ChartDonut; source: string;
  windows: readonly [WindowId, ...WindowId[]]; modelGroups: boolean;
  usage: "account" | "local" | "quota"; primaryGroup?: string; connector?: SubscriptionConnector;
};

export type SubscriptionId = "overview" | "claude" | "antigravity" | `custom-${string}`;
export type ProviderDestination = Exclude<SubscriptionId, "overview">;

export const subscriptions: readonly Subscription[] = [
  { id: "overview", name: "Codex", icon: ChartDonut, source: "账号额度",
    windows: ["seven_day"], modelGroups: false, usage: "account" },
  { id: "claude", name: "Claude Code", icon: Sparkle, source: "Claude Code CLI",
    windows: ["seven_day", "five_hour"], modelGroups: false, usage: "local" },
  { id: "antigravity", name: "Antigravity", icon: Atom, source: "Antigravity CLI",
    windows: ["seven_day", "five_hour"], modelGroups: true, usage: "quota", primaryGroup: "Gemini Models" },
];

export function activeSubscriptions(settings?: AppSettings): Subscription[] {
  return [
    ...subscriptions.filter(entry => !settings?.disabledSubscriptions?.includes(entry.id)),
    ...(settings?.customSubscriptions ?? []).filter(entry => isSubscriptionId(entry.id)).map(entry => {
      const connector = entry.connector ?? undefined;
      const preset = connector ? subscriptionPresets[connector] : undefined;
      return {
        id: entry.id as SubscriptionId, name: entry.name, icon: ChartDonut,
        source: preset?.source ?? "手动额度", connector,
        windows: preset?.api ? preset.windows : [entry.window] as const,
        modelGroups: connector === "minimax" || connector === "minimaxCn", usage: "quota" as const,
      };
    }),
  ];
}

export function isSubscriptionId(value: unknown): value is SubscriptionId {
  return subscriptions.some(subscription => subscription.id === value)
    || (typeof value === "string" && /^custom-[a-z0-9-]{1,57}$/.test(value));
}

import { ChartDonut, SlidersHorizontal } from "@phosphor-icons/react";
import type { AppSettings } from "../types/settings";
import { BrandMark } from "./BrandMark";

import { activeSubscriptions, subscriptions, type SubscriptionId } from "../lib/subscriptions";
export type { ProviderDestination } from "../lib/subscriptions";
export type DashboardDestination = "home" | SubscriptionId | "settings";

export function AppSidebar({
  destination,
  version,
  onNavigate,
  multiProvider = false,
  settings,
}: {
  destination: DashboardDestination;
  version: string;
  onNavigate: (destination: DashboardDestination) => void;
  multiProvider?: boolean;
  settings?: AppSettings;
}) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark">
          <BrandMark />
        </span>
        <strong>QuotaDial</strong>
      </div>

      <nav className="sidebar-nav" aria-label="主导航">
        {multiProvider && (
          <button className={`nav-item ${destination === "home" ? "active" : ""}`}
            aria-current={destination === "home" ? "page" : undefined} type="button" onClick={() => onNavigate("home")}>
            <ChartDonut size={18} /> 订阅总览
          </button>
        )}
        {(multiProvider ? activeSubscriptions(settings) : subscriptions.slice(0, 1)).map(({ id, name, icon: Icon }) => (
          <button key={id} type="button" className={`nav-item ${destination === id ? "active" : ""}`}
            aria-current={destination === id ? "page" : undefined} onClick={() => onNavigate(id)}>
            <Icon size={18} />{multiProvider ? name : "使用概览"}
          </button>
        ))}
        <button
          className={`nav-item ${destination === "settings" ? "active" : ""}`}
          type="button"
          aria-current={destination === "settings" ? "page" : undefined}
          onClick={() => onNavigate("settings")}
        >
          <SlidersHorizontal size={18} />
          设置
        </button>
      </nav>

      <div className="sidebar-footer">
        <p>QuotaDial v{version}</p>
        <a
          href="https://yetform.cyhao.space/"
          target="_blank"
          rel="noreferrer"
        >
          © 2026 yetform
        </a>
      </div>
    </aside>
  );
}

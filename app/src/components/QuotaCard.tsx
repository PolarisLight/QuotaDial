import {
  ArrowClockwise,
  CurrencyDollar,
  Devices,
  Percent,
  Timer,
} from "@phosphor-icons/react";
import type { MonthlyValueSummary } from "../lib/costSummary";
import type { QuotaView } from "../types/dashboard";

interface QuotaCardProps {
  quota: QuotaView;
  observedAt: number;
  refreshing: boolean;
  monthlyValue?: MonthlyValueSummary;
  extraMetrics?: { label: string; value: string }[];
  onRefresh: () => void;
  hideRefresh?: boolean;
}

function formatDate(timestamp: number) {
  return new Intl.DateTimeFormat("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(new Date(timestamp * 1_000));
}

function formatTime(timestamp: number) {
  return new Intl.DateTimeFormat("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
  }).format(new Date(timestamp * 1_000));
}

export function QuotaCard({
  quota,
  observedAt,
  refreshing,
  monthlyValue,
  extraMetrics,
  onRefresh,
  hideRefresh = false,
}: QuotaCardProps) {
  const usedPercent = Math.min(100, Math.max(0, quota.usedPercent));
  const quotaState =
    usedPercent >= 90 ? "critical" : usedPercent >= 70 ? "warning" : "";

  return (
    <section className="panel quota-card" aria-labelledby="quota-heading">
      <div className="panel-heading">
        <div>
          <span className="eyebrow">账号额度</span>
          <h2 id="quota-heading">{quota.label}</h2>
        </div>
        {!hideRefresh && <button
          className="icon-button"
          type="button"
          aria-label="刷新账号额度"
          disabled={refreshing}
          onClick={onRefresh}
        >
          <ArrowClockwise
            className={refreshing ? "refreshing" : undefined}
            size={18}
          />
        </button>}
      </div>

      <div className="quota-value">
        <strong>{Math.round(quota.remainingPercent)}%</strong>
        <span>剩余</span>
      </div>

      <div
        className={`quota-track ${quotaState}`}
        role="progressbar"
        aria-label={`已消耗 ${Math.round(usedPercent)}%`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={usedPercent}
      >
        <span style={{ width: `${usedPercent}%` }} />
      </div>
      <div className="quota-scale">
        <span>已消耗 {Math.round(usedPercent)}%</span>
        <span>剩余 {Math.round(quota.remainingPercent)}%</span>
      </div>

      <dl className="quota-meta">
        <div>
          <dt>
            <Timer size={16} />
            计划恢复
          </dt>
          <dd>{quota.resetsAt > 0 ? formatDate(quota.resetsAt) : "暂无重置时间"}</dd>
        </div>
        {monthlyValue && (
          <>
            <div>
              <dt><Devices size={16} />统计范围</dt>
              <dd>所有设备</dd>
            </div>
            <div className="quota-cost">
              <dt><CurrencyDollar size={16} />本月等效价值</dt>
              <dd>
                <strong>{monthlyValue.value}</strong>
                <small>{monthlyValue.note}</small>
              </dd>
            </div>
            <div className="quota-cost">
              <dt><Percent size={16} />回本比例</dt>
              <dd>
                <strong>{monthlyValue.roi}</strong>
                <small>{monthlyValue.roiNote}</small>
              </dd>
            </div>
          </>
        )}
        {extraMetrics?.map(metric => (
          <div key={metric.label}><dt>{metric.label}</dt><dd>{metric.value}</dd></div>
        ))}
      </dl>

      {monthlyValue && <p className="last-updated">最近刷新 {formatTime(observedAt)}</p>}
    </section>
  );
}

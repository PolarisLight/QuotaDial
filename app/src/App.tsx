import { Dashboard } from "./components/Dashboard";
import { ProviderPreview } from "./components/ProviderPreview";
import { TrayPanel } from "./components/TrayPanel";
import { isSubscriptionId } from "./lib/subscriptions";

const params = new URLSearchParams(window.location.search);
const tray = params.get("view") === "tray";
const preview = params.get("preview");
const desktopPreview = params.has("desktopPreview");
const native = !preview && "__TAURI_INTERNALS__" in window;

document.documentElement.dataset.window = tray || preview === "tray" ? "tray" : "main";

export default function App() {
  if (preview === "tray" || (desktopPreview && tray)) return <ProviderPreview compact live={desktopPreview} onNavigate={id => {
    const target = new URL(window.location.href);
    target.searchParams.delete("view");
    if (!desktopPreview) target.searchParams.set("preview", "main");
    target.searchParams.set("provider", id);
    if (window.top) window.top.location.href = target.href;
  }} />;
  if (tray) return native ? <ProviderPreview compact live /> : <TrayPanel />;
  const provider = preview === "main" || desktopPreview ? params.get("provider") : null;
  const initialDestination = isSubscriptionId(provider) ? provider : undefined;
  return <Dashboard initialDestination={initialDestination} renderHome={(codex, navigate, settings) => (
    <ProviderPreview compact={false} live={native} overview codex={codex} settings={settings}
      onNavigate={id => navigate(id)} />
  )} renderProvider={(destination, settings, saveSettings) => (
    <ProviderPreview key={destination} compact={false} live={native}
      initialProvider={destination} embedded settings={settings} onSaveSettings={saveSettings} />
  )} />;
}

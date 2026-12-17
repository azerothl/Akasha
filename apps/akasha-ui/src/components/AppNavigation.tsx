import { useEffect, useState } from "react";
import { NAV_GROUP_LABEL_KEYS, NAV_ITEMS, type NavGroupId, type NavItem, type Tab } from "../navigation/types";
import { NavIcon } from "./NavIcon";
import { Tooltip } from "./Tooltip";

type Props = {
  tab: Tab;
  setTab: (t: Tab) => void;
  t: (key: string) => string;
  collapsed?: boolean;
  onToggleCollapse?: () => void;
  simple?: boolean;
};

const GROUP_ORDER: NavGroupId[] = ["primary", "workspace", "operations", "data", "help"];
const primary = new Set(["chat", "research", "tasks", "notes", "modules", "docs", "settings"]);
const mainItems = NAV_ITEMS.filter(item => primary.has(item.id));
const extraItems = NAV_ITEMS.filter(item => !primary.has(item.id));

export function SidebarToggle({ collapsed, label, onClick }: {
  collapsed: boolean;
  label: string;
  onClick: () => void;
}) {
  return (
    <button type="button" className="sidebar-nav-collapse-btn" onClick={onClick}
      title={label} aria-label={label} aria-expanded={!collapsed}>
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
        strokeWidth="1.75" strokeLinecap="round" aria-hidden>
        <rect x="3" y="4" width="18" height="16" rx="3" />
        <path d="M9 4v16" />
      </svg>
    </button>
  );
}

export function AppNavigation({ tab, setTab, t, collapsed, onToggleCollapse, simple }: Props) {
  const [moreOpen, setMoreOpen] = useState(!primary.has(tab));
  useEffect(() => { if (!primary.has(tab)) setMoreOpen(true); }, [tab]);

  const renderItem = (item: NavItem) => {
    const label = t(item.labelKey);
    const tip = item.shortcut ? `${label} (${item.shortcut})` : label;
    const icon = <span className="sidebar-nav-icon" aria-hidden><NavIcon id={item.id} /></span>;
    return (
      <button key={item.id} type="button" role="tab" id={`tab-${item.id}`}
        aria-selected={tab === item.id} aria-controls={`panel-${item.id}`}
        className={tab === item.id ? "active" : ""} onClick={() => setTab(item.id)}
        aria-label={label} aria-keyshortcuts={item.shortcut} title={collapsed ? undefined : tip}>
        {collapsed ? (
          <Tooltip content={tip} placement="right" className="sidebar-nav-tooltip">{icon}</Tooltip>
        ) : <>{icon}{label}</>}
      </button>
    );
  };

  return (
    <nav className={`sidebar-nav-grouped ${collapsed ? "sidebar-nav-collapsed" : ""}`} aria-label={t("nav.main")}>
      {onToggleCollapse && (
        <SidebarToggle collapsed={!!collapsed} onClick={onToggleCollapse} label={t("nav.toggle_sidebar")} />
      )}
      <div role="tablist" aria-orientation="vertical" aria-label={t("nav.main")}>
        {simple ? (
          <div className="sidebar-nav-group">{mainItems.map(renderItem)}</div>
        ) : GROUP_ORDER.map(group => (
          <div key={group} className="sidebar-nav-group">
            {!collapsed && <p className="sidebar-nav-group-label">{t(NAV_GROUP_LABEL_KEYS[group])}</p>}
            {NAV_ITEMS.filter(item => item.group === group).map(renderItem)}
          </div>
        ))}
      </div>
      {simple && <details className="sidebar-nav-more" open={moreOpen} onToggle={event => setMoreOpen(event.currentTarget.open)}>
        <summary aria-label={t("nav.more_tools")} title={t("nav.more_tools")}>
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden>
            <rect x="3" y="3" width="7" height="7" rx="1" /><rect x="14" y="3" width="7" height="7" rx="1" />
            <rect x="3" y="14" width="7" height="7" rx="1" /><rect x="14" y="14" width="7" height="7" rx="1" />
          </svg>
          {!collapsed && t("nav.more_tools")}
        </summary>
        <div className="sidebar-nav-group" role="tablist" aria-orientation="vertical" aria-label={t("nav.more_tools")}>
          {extraItems.map(renderItem)}
        </div>
      </details>}
    </nav>
  );
}

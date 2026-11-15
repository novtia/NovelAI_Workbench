import { useEffect, useState } from "react";
import {
  ArrowLeft,
  CornerDownLeft,
  ExternalLink,
  Globe,
  RefreshCw,
} from "lucide-react";
import { mediaApi } from "@/api";
import { normalizeWebUrl } from "@/data";
import { pushToast, useSession, useTabs } from "@/state";

export function WebPageView() {
  const activeTab = useTabs((s) => s.tabs.find((t) => t.id === s.activeId));
  const updateWebTabUrl = useTabs((s) => s.updateWebTabUrl);
  const setView = useSession((s) => s.setView);
  const [reloadKey, setReloadKey] = useState(0);

  const webUrl = normalizeWebUrl(activeTab?.webUrl || "");
  const webTitle = activeTab?.webTitle || webUrl || "网页";
  const [draftUrl, setDraftUrl] = useState(webUrl);

  useEffect(() => {
    setDraftUrl(webUrl);
  }, [webUrl]);

  function handleNavigateUrl(e: React.FormEvent) {
    e.preventDefault();
    if (!activeTab) return;
    const next = normalizeWebUrl(draftUrl);
    if (!next) return;
    updateWebTabUrl(activeTab.id, next);
  }

  async function handleOpenExternal() {
    if (!webUrl) return;
    try {
      await mediaApi.openExternalUrl(webUrl);
    } catch {
      window.open(webUrl, "_blank", "noopener,noreferrer");
    }
    pushToast("已在系统浏览器打开");
  }

  return (
    <section className="view active" id="view-web">
      <div className="w-page">
        <div className="w-bar">
          <div className="w-bar-left">
            <button
              type="button"
              className="btn w-back-btn"
              title="切换当前标签回媒体导航首页"
              onClick={() => setView("media")}
            >
              <ArrowLeft />
              <span>媒体导航</span>
            </button>
            <span className="w-title" title={webTitle}>
              <Globe className="w-title-ico" />
              {webTitle}
            </span>
          </div>

          <form className="w-addr" onSubmit={handleNavigateUrl}>
            <input
              type="text"
              className="w-addr-input"
              spellCheck={false}
              placeholder="输入任意网址后按回车跳转（如 https://www.pixiv.net）…"
              value={draftUrl}
              onFocus={(e) => e.currentTarget.select()}
              onChange={(e) => setDraftUrl(e.target.value)}
            />
            <button
              type="submit"
              className="w-addr-go"
              title="跳转到输入的网址"
            >
              <CornerDownLeft />
            </button>
          </form>

          <div className="w-bar-right">
            <button
              type="button"
              className="btn w-icon-btn"
              title="重新加载页面"
              onClick={() => setReloadKey((k) => k + 1)}
            >
              <RefreshCw />
              <span>刷新</span>
            </button>
            <button
              type="button"
              className="btn w-icon-btn"
              title="若目标站点限制内嵌 (X-Frame-Options)，可在系统默认浏览器中打开"
              onClick={() => void handleOpenExternal()}
            >
              <ExternalLink />
              <span>外部浏览器打开</span>
            </button>
          </div>
        </div>

        <div className="w-body">
          {webUrl ? (
            <iframe
              key={`${webUrl}-${reloadKey}`}
              className="w-frame"
              src={webUrl}
              title={webTitle}
              referrerPolicy="no-referrer-when-downgrade"
              allow="clipboard-read; clipboard-write; fullscreen"
            />
          ) : (
            <div className="w-empty">
              <p>未指定有效的网页地址。</p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => setView("media")}
              >
                返回媒体导航
              </button>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

export { WebPageView as default };

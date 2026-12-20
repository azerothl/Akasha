import { useEffect, useState } from "react";

type Fetcher = (path: string, init?: RequestInit) => Promise<{ ok: boolean; text: string }>;
export type Profile = {
  id: string; name: string; system_prompt: string;
  chat: { provider: string; model: string; tools: string[]; archived: boolean };
};
export const uuid = () => crypto.randomUUID().replace(/-/g, "");
export const owner = (sid?: string | null) => /^agent_([a-f0-9]{32})_[a-f0-9]{32}$/i.exec(sid ?? "")?.[1];
export const newSession = (id?: string) => id ? `agent_${id}_${uuid()}` : crypto.randomUUID();
export const endpoint = "/api/chat-agents";

export function usePersonalAgents(fetcher: Fetcher, online: boolean) {
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!online) return;
    let active = true;
    fetcher(endpoint).then(res => {
      if (!res.ok) throw Error();
      const list = JSON.parse(res.text).profiles;
      if (!Array.isArray(list)) throw Error();
      if (active) { setProfiles(list); setFailed(false); }
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [fetcher, online]);
  async function save(p: Profile) {
    const res = await fetcher(endpoint, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(p) });
    if (!res.ok) throw Error();
    const saved: Profile = JSON.parse(res.text);
    setProfiles(prev => [...prev.filter(x => x.id !== saved.id), saved].sort((a,b) => a.name.localeCompare(b.name)));
  }
  return { profiles, failed, save, fetcher };
}

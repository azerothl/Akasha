// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { I18nProvider } from "../useI18n";
import { NotificationProvider } from "../notifications/NotificationContext";
import { DeepResearchPanel } from "./DeepResearchPanel";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

beforeEach(() => {
  localStorage.clear();
});

describe("DeepResearchPanel", () => {
  it("keeps original text and source links on timeout without showing unverified summaries", async () => {
    const fetchEndpoint = vi.fn(async (path: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}"));
      if (path === "/api/privacy") return {ok:true,status:200,text:'{"services":[],"search_services":[],"grants":[]}'};
      if (path.endsWith("/start")) return body.topic
        ? {ok:true,status:200,text:'{"run_id":"slow"}'}
        : {ok:false,status:400,text:'{"error":"missing_topic"}'};
      return {ok:true,status:200,text:JSON.stringify({
        id:"slow",topic:"Rust",phase:"error",round:1,max_rounds:1,branches:[],evolving_report:"",
        error:"research_timeout",search_degraded:false,diagnostics:{retained:1},
        findings:[
          {url:"https://example.org/news",evidence:"Original release announcement",summary:"Unverified draft"},
          {url:"javascript:alert(1)",evidence:"Unsafe source"},
        ],
      })};
    });
    render(<I18nProvider><NotificationProvider><DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr"/></NotificationProvider></I18nProvider>);
    fireEvent.change(screen.getByRole("textbox"), {target:{value:"Rust"}});
    fireEvent.click(screen.getByRole("button",{name:"Lancer la recherche"}));
    expect(await screen.findByText("Original release announcement")).toBeDefined();
    expect(screen.getByRole("link",{name:"Consulter la source"}).getAttribute("href")).toBe("https://example.org/news");
    expect(screen.queryByText(/Unsafe source|Unverified draft/)).toBeNull();
  });
  it.each([true, false])("handles a discovered source without restarting (grant=%s)", async (grant) => {
    const scope="task:00000000-0000-4000-8000-000000000001";
    const started: unknown[]=[];const permissions: unknown[]=[];
    const fetchEndpoint=vi.fn(async(path:string,init?:RequestInit)=>{
      const body=JSON.parse(String(init?.body??"{}"));
      if(path==="/api/privacy")return {ok:true,status:200,text:JSON.stringify({services:[],search_services:[],grants:[],memory:{state:"encrypted",encrypted_at_rest:true}})};
      if(path==="/api/permissions/remote"){permissions.push(body);return {ok:true,status:200,text:'{"ok":true}'};}
      if(path==="/api/research/deep/start"){
        if(!body.topic)return {ok:false,status:400,text:'{"error":"missing_topic"}'};
        started.push(body);return {ok:true,status:200,text:'{"run_id":"same-research"}'};
      }
      return {ok:true,status:200,text:JSON.stringify({id:"same-research",topic:"Sujet synthétique",phase:"reading",round:1,max_rounds:4,branches:[],evolving_report:"",search_degraded:false,pending_permission:{scope,recipient:"web:https://source.example",data_classes:["web_url"]}})};
    });
    render(<I18nProvider><NotificationProvider><DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr"/></NotificationProvider></I18nProvider>);
    fireEvent.change(screen.getByRole("textbox"),{target:{value:"Sujet synthétique"}});
    const start=screen.getByRole("button",{name:"Lancer la recherche"});
    await waitFor(()=>expect((start as HTMLButtonElement).disabled).toBe(false));fireEvent.click(start);
    if (grant) {
      fireEvent.click(await screen.findByRole("button",{name:"Autoriser cette source pour cette recherche"}));
      await waitFor(()=>expect(permissions).toEqual([{confirmed:true,scope,consents:[{recipient:"web:https://source.example",data_classes:["web_url"]}]}]));
    } else {
      fireEvent.click(await screen.findByRole("button",{name:"Continuer avec les sites déjà autorisés"}));
      await waitFor(()=>expect(fetchEndpoint).toHaveBeenCalledWith("/api/research/deep/runs/same-research/authorized-only",{method:"POST"}));
      expect(permissions).toEqual([]);
    }
    expect(started).toHaveLength(1);
    expect(screen.getByRole("button",{name:"Annuler"})).toBeDefined();
  });
  it("shows the unconsulted-citation diagnostic and blocks report export", async () => {
    const diagnostic = "research_report_unconsulted_citations: https://example.invalid/not-consulted";
    const fetchEndpoint = vi.fn(async (path: string, init?: RequestInit) => {
      if (path === "/api/privacy") return {ok:true,status:200,text:JSON.stringify({services:[],search_services:[],grants:[],memory:{state:"encrypted",encrypted_at_rest:true}})};
      if (path === "/api/research/deep/start" && init?.method === "POST") {
        const request = JSON.parse(String(init.body ?? "{}")) as { topic?: string };
        if (!request.topic?.trim()) {
          return { ok: false, status: 400, text: JSON.stringify({ error: "missing_topic" }) };
        }
        return { ok: true, status: 200, text: JSON.stringify({ run_id: "run-235" }) };
      }
      if (path === "/api/research/deep/runs/run-235") {
        return {
          ok: true,
          status: 200,
          text: JSON.stringify({
            id: "run-235",
            topic: "Une recherche avec une citation non consultée",
            phase: "error",
            round: 1,
            max_rounds: 4,
            branches: [],
            evolving_report: "",
            report_markdown: null,
            report_meta: null,
            search_degraded: false,
            error: diagnostic,
          }),
        };
      }
      throw new Error(`Unexpected research API request: ${path}`);
    });
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);

    render(
      <I18nProvider>
        <NotificationProvider>
          <DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr" />
        </NotificationProvider>
      </I18nProvider>,
    );

    await waitFor(() => expect(fetchEndpoint).toHaveBeenCalledWith(
      "/api/research/deep/start",
      expect.objectContaining({ method: "POST" }),
    ));

    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "Une recherche avec une citation non consultée" },
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Lancer la recherche" }));
    });

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(diagnostic);
    expect(fetchEndpoint).toHaveBeenCalledWith("/api/research/deep/runs/run-235");
    expect(screen.queryByRole("toolbar")).toBeNull();
    expect(screen.queryByLabelText("Rapport de recherche")).toBeNull();
    expect(openSpy).not.toHaveBeenCalled();
  });
  it("sends research consent before starting and clears it after a failed start", async () => {
    const recipient={name:"Service synthétique",endpoint:"https://example.invalid",recipient:"model:test",local:false,data_classes:["message"]};
    const sent:unknown[]=[];
    const fetchEndpoint=vi.fn(async(path:string,init?:RequestInit)=>{
      if(path==="/api/privacy")return {ok:true,status:200,text:JSON.stringify({services:[recipient],search_services:[],grants:[],memory:{state:"encrypted",encrypted_at_rest:true}})};
      const body=JSON.parse(String(init?.body??"{}"));
      if(body.topic){sent.push(body.remote_consents);return {ok:false,status:500,text:"failure"};}
      return {ok:false,status:400,text:'{"error":"missing_topic"}'};
    });
    render(<I18nProvider><NotificationProvider><DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr"/></NotificationProvider></I18nProvider>);
    fireEvent.click(screen.getByText("Modèles locaux · services distants bloqués"));
    const choice=await screen.findByRole("checkbox");fireEvent.click(choice);
    fireEvent.change(screen.getByRole("textbox"),{target:{value:"Sujet fictif"}});
    const start=screen.getByRole("button",{name:"Lancer la recherche"});
    await waitFor(()=>expect((start as HTMLButtonElement).disabled).toBe(false));fireEvent.click(start);
    await waitFor(()=>expect(sent).toEqual([[{recipient:"model:test",data_classes:["message"]}]]));
    await waitFor(()=>expect((choice as HTMLInputElement).checked).toBe(false));
    fireEvent.click(start);await waitFor(()=>expect(sent[1]).toEqual([]));
  });
});

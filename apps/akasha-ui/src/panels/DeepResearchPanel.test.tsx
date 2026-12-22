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
    fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}), {target:{value:"Rust"}});
    fireEvent.click(screen.getByRole("button",{name:"Lancer la recherche"}));
    expect(await screen.findByText("Original release announcement")).toBeDefined();
    expect(screen.getByRole("link",{name:"Consulter la source"}).getAttribute("href")).toBe("https://example.org/news");
    expect(screen.queryByText(/Unsafe source|Unverified draft/)).toBeNull();
  });
  it.each([true, false, "all"])("handles a discovered source without restarting (grant=%s)", async (grant) => {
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
    fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}),{target:{value:"Sujet synthétique"}});
    const start=screen.getByRole("button",{name:"Lancer la recherche"});
    await waitFor(()=>expect((start as HTMLButtonElement).disabled).toBe(false));fireEvent.click(start);
    if (grant === "all") {
      fireEvent.click(await screen.findByRole("button",{name:"Autoriser toutes les sources pour cette recherche"}));
      await waitFor(()=>expect(fetchEndpoint).toHaveBeenCalledWith("/api/research/deep/runs/same-research/allow-all-sources",{method:"POST",body:'{"confirmed":true}'}));
      expect(permissions).toEqual([]);
    } else if (grant) {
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

    fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}), {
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
    fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}),{target:{value:"Sujet fictif"}});
    const start=screen.getByRole("button",{name:"Lancer la recherche"});
    await waitFor(()=>expect((start as HTMLButtonElement).disabled).toBe(false));fireEvent.click(start);
    await waitFor(()=>expect(sent).toEqual([[{recipient:"model:test",data_classes:["message"]}]]));
    await waitFor(()=>expect((choice as HTMLInputElement).checked).toBe(false));
    fireEvent.click(start);await waitFor(()=>expect(sent[1]).toEqual([]));
  });
});

it("only reads selected notes and keeps private text out of research requests and history",async()=>{
 const fetchEndpoint=vi.fn(async(path:string,init?:RequestInit)=>{
   const ok=(v:unknown)=>({ok:true,status:200,text:JSON.stringify(v)});
   if(path==="/api/notes")return ok({notes:[{id:"id1",title:"Carnet privé"}]});
   if(path==="/api/notes/id1")return ok({title:"Carnet privé",content:"Le circuit électrique privé P123.\nInutile Q987"});
   if(path.endsWith("/start"))return JSON.parse(String(init?.body)).topic?ok({run_id:"n1"}):{ok:false,status:400,text:"{}"};
   if(path.endsWith("/runs/n1"))return ok({id:"n1",phase:"done",topic:"Circuit",branches:[],max_rounds:1,report_markdown:"## Circuit électrique\nLe circuit électrique est fermé.",report_meta:{sources:[],providers_used:[],word_count:5}});
   return ok({services:[],search_services:[],grants:[]});
 });
 render(<I18nProvider><NotificationProvider><DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr"/></NotificationProvider></I18nProvider>);
 expect(fetchEndpoint.mock.calls.some(([p])=>p.includes("/notes"))).toBe(false);
 fireEvent.click(screen.getByText("Parcourir les notes Akasha"));
 await screen.findByText("Carnet privé");
 expect(fetchEndpoint.mock.calls.some(([p])=>p.includes("/notes/id1"))).toBe(false);
 fireEvent.change(screen.getByLabelText(/Ajouter une note/),{target:{value:"id1"}});
 await screen.findByText("Retirer");
 fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}),{target:{value:"Circuit électrique"}});
 expect(screen.queryByLabelText("effet de la température")).toBeNull();
 fireEvent.click(screen.getByText("Lancer la recherche"));
 await waitFor(()=>expect(localStorage.getItem("akasha_deep_research_v2")).toContain("P123"));
 expect(localStorage.getItem("akasha_deep_research_v2")).not.toContain("Q987");
 expect(JSON.stringify(fetchEndpoint.mock.calls)).not.toMatch(/P123|Q987|Carnet privé/);
});

it("keeps local consent through polling and sends only matches after Web research",async()=>{
 const bodies:Array<[string,string]>=[];
 let polls=0;
 const url="https://example.org/article";
 const fetchEndpoint=vi.fn(async(path:string,init?:RequestInit)=>{
   const ok=(v:unknown)=>({ok:true,status:200,text:JSON.stringify(v)});
   if(init?.body)bodies.push([path,String(init.body)]);
   if(path.endsWith("/start"))return JSON.parse(String(init?.body)).topic?ok({run_id:"run2"}):{ok:false,status:400,text:"{}"};
   if(path.endsWith("/illustrate"))return ok({edges:[],analyses:[{note:0,url,interpretation:"Mesure compatible",limit:"À confirmer"}]});
   if(path.endsWith("/runs/run2"))return ++polls===1?ok({id:"run2",phase:"reading",topic:"Circuit",branches:[],max_rounds:1}):ok({id:"run2",phase:"done",topic:"Circuit",branches:[],max_rounds:1,report_markdown:"## Circuit électrique\nLe circuit électrique est fermé. [S1](<"+url+">)",report_meta:{sources:[{url,title:"Circuit"}],providers_used:[],word_count:8}});
   return ok({services:[],search_services:[],grants:[]});
 });
 render(<I18nProvider><NotificationProvider><DeepResearchPanel fetchEndpoint={fetchEndpoint} locale="fr"/></NotificationProvider></I18nProvider>);
 fireEvent.click(screen.getByText(/Notes et fichiers locaux/));
 fireEvent.change(screen.getByLabelText("Note personnelle"),{target:{value:"Circuit électrique P123 à 29 °C.\nInutile Q987"}});
 fireEvent.click(screen.getByLabelText(/Faire analyser/));
 fireEvent.change(screen.getByRole("textbox",{name:"Sujet de recherche"}),{target:{value:"Circuit électrique"}});
 fireEvent.click(screen.getByLabelText("effet de la température"));
 fireEvent.click(screen.getByText("Lancer la recherche"));
 await waitFor(()=>expect(localStorage.getItem("akasha_deep_research_v2")).toContain("Mesure compatible"),{timeout:4000});
 expect(bodies.filter(([p])=>!p.endsWith("/illustrate")).some(([,t])=>t.includes("P123"))).toBe(false);
 expect(JSON.parse(bodies.find(([p])=>p.endsWith("/illustrate"))![1]).notes).toEqual(["Circuit électrique P123 à 29 °C."]);
 const start=bodies.find(([path,body])=>path.endsWith("/start")&&JSON.parse(body).topic)![1];
 expect(JSON.parse(start).focus).toEqual(["temperature"]);
 expect(start).not.toContain("29 °C");
});

it("launches one isolated Web research request from the chat composer", async () => {
  const starts: Record<string,unknown>[]=[];
  const fetchEndpoint=vi.fn(async(path:string, init?:RequestInit)=>{
    const body=JSON.parse(String(init?.body||"{}"));
    if(path.endsWith("/start")){
      if(!body.topic)return {ok:false,status:400,text:"{}"};
      starts.push(body);
      return {ok:false,status:503,text:"{}"};
    }
    return {ok:true,status:200,text:'{"services":[],"search_services":[],"grants":[]}'};
  });
  const handled=vi.fn();
  const launch={topic:"  Explication du cache  ",rounds:2};
  const tree=()=> <I18nProvider><NotificationProvider><DeepResearchPanel locale="fr" fetchEndpoint={fetchEndpoint} chatLaunch={launch} onLaunchHandled={handled}/></NotificationProvider></I18nProvider>;
  const view=render(tree());
  await waitFor(()=>expect(starts).toHaveLength(1));
  view.rerender(tree());
  expect(handled).toHaveBeenCalledTimes(1);
  expect(starts).toEqual([{topic:"Explication du cache",max_rounds:2,max_time_secs:1200,focus:[],remote_consents:[]}]);
});

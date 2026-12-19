// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { PersonalAgents } from "./PersonalAgents";
import { newSession, owner, type Profile } from "../hooks/usePersonalAgents";

afterEach(cleanup);

it("keeps the agent across forks and separates it from ordinary sessions", () => {
  const agent = "1".repeat(32);
  const a = newSession(agent);
  const b = newSession(owner(a));
  expect(a).not.toBe(b);
  expect(owner(b)).toBe(agent);
  expect(owner(newSession())).toBeUndefined();
  expect(owner("agent_old_session")).toBeUndefined();
});

it("groups only the selected agent's threads and starts another with the same owner", () => {
  const id = "a".repeat(32);
  const profile: Profile = { id, name: "Scribe", system_prompt: "Review", chat: { provider:"codex",model:"default",tools:[],archived:false } };
  const chat = newSession(id);
  const start = vi.fn(), select = vi.fn();
  const threads = [chat,newSession(),newSession("b".repeat(32))].map((id,i)=>({id,title:"Test "+i,createdAt:"",updatedAt:""}));
  render(<PersonalAgents agents={{ profiles:[profile], failed:false, save:vi.fn(), fetcher:vi.fn() }} en={false} active={chat} threads={threads} start={start} select={select}/>);
  expect(screen.queryByText("Test 1")).toBeNull();
  expect(screen.queryByText("Test 2")).toBeNull();
  fireEvent.click(screen.getByText("Test 0"));
  expect(select).toHaveBeenCalledWith(chat);
  fireEvent.click(screen.getByText(/Nouvelle discussion/));
  expect(start).toHaveBeenCalledWith(id);
});

it("saves a role, provider and explicit tool choice before opening the thread", async () => {
  // jsdom does not implement native dialog activation.
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
    configurable: true, value(this: HTMLDialogElement) { this.open = true; },
  });
  const start = vi.fn(), save = vi.fn().mockResolvedValue(undefined);
  const fetcher = vi.fn(async (path:string) => ({ok:true,text:JSON.stringify(path.endsWith("/tools") ?
    {tools:["read_file","write_file","notes_list"].map(name=>({name,allowed:true,runnable:true,description:name}))} :
    {codex:"connected"})}));
  render(<PersonalAgents agents={{ profiles:[], failed:false, save, fetcher }} en={false} threads={[]} start={start} select={vi.fn()} />);
  fireEvent.click(screen.getByText(/Créer un agent/));
  fireEvent.change(screen.getByLabelText("Nom"),{target:{value:"Scribe"}});
  fireEvent.change(screen.getByLabelText("Rôle et consignes"),{target:{value:"Relis"}});
  fireEvent.change(screen.getByRole("combobox"),{target:{value:"codex"}});
  const model = screen.getByLabelText(/^Modèle /);
  for (const value of ["-bad", "bad\\path"]) {
    fireEvent.change(model, {target:{value}});
    expect((screen.getByText("Créer et discuter") as HTMLButtonElement).disabled).toBe(true);
  }
  fireEvent.change(model, {target:{value:"default"}});
  fireEvent.click(await screen.findByText("Tout sélectionner"));
  expect((screen.getByLabelText("notes_list") as HTMLInputElement).checked).toBe(true);
  fireEvent.change(screen.getByLabelText("Rechercher un outil"),{target:{value:"write"}});
  expect(fireEvent.keyDown(screen.getByLabelText("Rechercher un outil"), {key:"Enter"})).toBe(false);
  expect(save).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Tout désélectionner (1)"));
  await screen.findByText(/CLI connecté/);
  fireEvent.click(screen.getByText("Créer et discuter"));
  await waitFor(()=>expect(save).toHaveBeenCalledOnce());
  const profile=save.mock.calls[0][0];
  expect(profile).toMatchObject({name:"Scribe",system_prompt:"Relis",chat:{provider:"codex",tools:["read_file","notes_list"]}});
  expect(start).toHaveBeenCalledWith(profile.id);
});

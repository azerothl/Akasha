// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { useFusionStudio, type FusionDraft } from "./useFusionStudio";

afterEach(cleanup);

const note: FusionDraft = { title: "Plan", markdown: "Première version", source: "notes" };
const edited: FusionDraft = { ...note, markdown: "Version corrigée" };
const reply: FusionDraft = { title: "Réponse", markdown: "Autre ouverture", source: "chat" };

function studio(sessionId: string | null) {
  return renderHook((id: string | null) => useFusionStudio(id), { initialProps: sessionId });
}

it("uses the first Markdown heading for unnamed and chat drafts and restores titles on undo", () => {
  const { result } = studio("a");
  const blank: FusionDraft = { title: "Sans titre", source: "blank", markdown: "" };
  act(() => result.current.show(blank));
  act(() => result.current.apply({ ...blank, markdown: "\r\n # Épisode 12 ###\r\n\r\nTexte" }));
  expect(result.current.draft?.title).toBe("Épisode 12");
  act(() => result.current.undo!());
  expect(result.current.draft).toEqual(blank);
  act(() => result.current.show({ ...reply, markdown: "# Entretien\n\n## Détail" }));
  expect(result.current.draft?.title).toBe("Entretien");
  act(() => result.current.apply({ ...note, markdown: "# Autre titre" }));
  expect(result.current.draft?.title).toBe(note.title);
});

it("keeps the document, visibility and undo history separate for each conversation", () => {
  const { result, rerender } = studio("a");
  act(() => result.current.show(note));
  act(() => result.current.apply(edited));
  act(() => result.current.toggle());
  expect(result.current.view).toBe("discussion");

  rerender("b");
  expect(result.current.draft).toBeUndefined();
  expect(result.current.open).toBe(false);
  expect(result.current.undo).toBeUndefined();
  act(() => result.current.show(reply));

  rerender("a");
  expect(result.current.draft).toEqual(edited);
  expect(result.current.open).toBe(false);
  act(() => result.current.undo!());
  expect(result.current.draft).toEqual(note);
  expect(result.current.open).toBe(true);
  expect(result.current.undo).toBeUndefined();
  act(() => result.current.remove("a"));
  expect(result.current.draft).toBeUndefined();
  rerender("b");
  expect(result.current.draft).toEqual(reply);
  expect(result.current.open).toBe(true);
});

it("requires a decision before replacing a nonempty document, with a reversible apply", () => {
  const { result, rerender } = studio("a");
  act(() => result.current.show(note));
  act(() => result.current.show(reply));
  expect(result.current.proposal).toEqual(reply);
  expect(result.current.draft).toEqual(note);
  rerender("b");
  expect(result.current.proposal).toBeNull();
  rerender("a");
  act(() => result.current.dismiss());
  expect(result.current.proposal).toBeNull();
  expect(result.current.draft).toEqual(note);
  expect(result.current.undo).toBeUndefined();

  act(() => result.current.show(reply));
  act(() => result.current.apply(result.current.proposal!));
  expect(result.current.proposal).toBeNull();
  expect(result.current.draft).toEqual(reply);
  act(() => result.current.undo!());
  expect(result.current.draft).toEqual(note);
});

it("reopens unchanged content without adding a revision or a replacement prompt", () => {
  const { result } = studio("a");
  act(() => result.current.show(note));
  act(() => result.current.toggle());
  act(() => result.current.setExpanded(true));
  act(() => result.current.show({ ...note }));
  expect(result.current.open).toBe(true);
  expect(result.current.view).toBe("document");
  expect(result.current.expanded).toBe(false);
  expect(result.current.proposal).toBeNull();
  expect(result.current.undo).toBeUndefined();
});

it("fills an empty draft directly and discards pending UI on a thread switch", () => {
  const { result } = studio("a");
  act(() => result.current.show({ title: "Blank", markdown: "  ", source: "blank" }));
  act(() => result.current.show(note));
  expect(result.current.draft).toEqual(note);
  expect(result.current.proposal).toBeNull();
  act(() => {
    result.current.setExpanded(true);
    result.current.setView("mission");
    result.current.show(reply);
  });
  act(() => result.current.resetView());
  expect(result.current.proposal).toBeNull();
  expect(result.current.view).toBe("discussion");
  expect(result.current.expanded).toBe(false);
  expect(result.current.draft).toEqual(note);
});

it("moves unsent work and its history to the ID assigned by the daemon only once", () => {
  const { result, rerender } = studio(null);
  act(() => result.current.show(note));
  act(() => result.current.apply(edited));
  act(() => result.current.adopt("assigned"));
  expect(result.current.draft).toBeUndefined();
  act(() => result.current.adopt("other"));
  rerender("assigned");
  expect(result.current.draft).toEqual(edited);
  act(() => result.current.undo!());
  expect(result.current.draft).toEqual(note);
  rerender("other");
  expect(result.current.draft).toBeUndefined();
});

it("does not overwrite either draft if the destination ID already has one", () => {
  const { result, rerender } = studio("existing");
  act(() => result.current.show(note));
  rerender(null);
  act(() => result.current.show(reply));
  act(() => result.current.adopt("existing"));
  expect(result.current.draft).toEqual(reply);
  rerender("existing");
  expect(result.current.draft).toEqual(note);
});

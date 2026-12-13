// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, afterEach, expect, test, vi } from "vitest";
import { BrainPilotPanel } from "./BrainPilotPanel";

import { createHash, webcrypto } from "node:crypto";
import { invoke, isTauri } from "@tauri-apps/api/core";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

const diff = "-VALUE = 1\n+VALUE = 2";
const hash = createHash("sha256").update(diff).digest("hex");

beforeEach(() => { vi.stubGlobal("crypto", webcrypto); });
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

const proposalId = "b7032ef0-3cc3-4217-9e7c-f572b285f8ba";

test("refreshes the same proposal and shows the verified diff and desktop path", async () => {
  const request = vi.fn()
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({
      result: { structuredContent: { proposal_id: proposalId, status: "running" } },
    }) })
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({
      result: { structuredContent: {
        proposal_id: proposalId,
        status: "awaiting_approval", validation: { status: "passed" },
        verified_diff: "-VALUE = 1\n+VALUE = 2", diff_sha256: hash,
        proposal_path: "C:/pilot/proposals/proposal", file: "value.py", test: "check.py",
      } },
    }) });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("Validating in Windows Sandbox");
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("Verified diff ready for review in Brain");
  expect(screen.getByText(hash)).toBeTruthy();
  expect(screen.getByText("C:/pilot/proposals/proposal")).toBeTruthy();
  expect(screen.getByText(/\+VALUE = 2/)).toBeTruthy();
  expect(request).toHaveBeenLastCalledWith("POST", "/api/mcp/runtime/brain/status",
    JSON.stringify({ proposal_id: proposalId }));
});

test("distinguishes preparation failure from an unavailable service", async () => {
  const request = vi.fn()
    .mockResolvedValueOnce({ ok: true, text: JSON.stringify({ result: { structuredContent: {
      proposal_id: proposalId,
      status: "failed", error: { code: "sandbox_test_failed", message: "The test failed." },
    } } }) })
    .mockResolvedValueOnce({ ok: false, text: "" });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  await screen.findByText("The test failed.");
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Brain is unavailable");
  expect(screen.queryByText("The test failed.")).toBeNull();
});

test("discards a diff returned for a different proposal", async () => {
  const request = vi.fn().mockResolvedValue({ ok: true, text: JSON.stringify({
    result: { structuredContent: {
      proposal_id: "c2d61330-cc3e-4128-aa75-79e469d7ca6a",
      status: "awaiting_approval", verified_diff: "-VALUE = 1\n+VALUE = 2",
    } },
  }) });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Brain did not return the requested proposal.");
  expect(screen.queryByText(/\+VALUE = 2/)).toBeNull();
});

const ready = { status: "awaiting_approval", ticket: "review", project: "C:/pilot/project", user: "test" };

async function openReview(overrides = {}, content = diff, expiry = "2099-01-01T00:00:00Z", fields = {}) {
  vi.mocked(isTauri).mockReturnValue(true);
  vi.mocked(invoke).mockResolvedValueOnce({ ...ready, ...overrides });
  const request = vi.fn().mockResolvedValue({ ok: true, text: JSON.stringify({
    result: { structuredContent: {
      proposal_id: proposalId, status: "awaiting_approval", validation: { status: "passed" },
      file: "value.py", test: "check.py", diff_sha256: hash, verified_diff: content,
      proposal_path: "C:/pilot/proposals/proposal", approval_expires_at: expiry, ...fields,
    } },
  }) });
  render(<BrainPilotPanel request={request} locale="en" />);
  fireEvent.change(screen.getByLabelText("Proposal ID"), { target: { value: "urn:uuid:" + proposalId } });
  fireEvent.click(screen.getByRole("button", { name: "Refresh status" }));
  return request;
}

test("binds the explicit decision to the exact native review, never to an MCP call", async () => {
  const request = await openReview();
  const button = await screen.findByText("Approve this diff…");
  expect(screen.getByText("C:/pilot/project")).toBeTruthy();
  expect(invoke).toHaveBeenCalledTimes(1);
  vi.mocked(invoke).mockResolvedValueOnce({ status: "applied", receipt_id: "receipt-1" });
  fireEvent.click(button);
  await screen.findByText("receipt-1");
  expect(invoke).toHaveBeenLastCalledWith("brain_review", { request: expect.objectContaining({
    action: "approve", ticket: "review", proposal_id: proposalId,
    view: expect.objectContaining({ file: "value.py", diff_sha256: hash }),
  }) });
  expect(request).toHaveBeenCalledTimes(1);
  expect(screen.queryByText("Approve this diff…")).toBeNull();
});

test("declines locally without requesting any signature", async () => {
  await openReview();
  fireEvent.click(await screen.findByText("Decline"));
  await screen.findByText("Approval declined");
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(screen.queryByText("Approve this diff…")).toBeNull();
});

test("reconnect only checks status after lost response", async () => {
  await openReview();
  const button = await screen.findByText("Approve this diff…");
  vi.mocked(invoke).mockRejectedValueOnce(new Error("lost")).mockResolvedValueOnce({ status: "applied" });
  fireEvent.click(button);
  await screen.findByText(/Outcome unknown/);
  expect(screen.queryByText("Approve this diff…")).toBeNull();
  fireEvent.click(screen.getByText("Refresh status"));
  await screen.findByText("Diff applied by Brain");
  expect(vi.mocked(invoke).mock.calls.map(([, data]) =>
    (data as { request: {action: string} }).request.action)).toEqual(["status", "approve", "status"]);
});

test.each(["expired", "stale_target", "refused", "application_in_doubt", "unavailable"])(
  "keeps desktop fallback but blocks approval on %s", async status => {
    await openReview({ status });
    await screen.findByText("C:/pilot/proposals/proposal");
    expect(screen.queryByText("Approve this diff…")).toBeNull();
  });

test("rejects a changed line ending before calling the native bridge", async () => {
  await openReview({}, diff.replace("\n", "\r\n"));
  expect((await screen.findByRole("alert")).textContent).toContain("Review mismatch");
  expect(invoke).not.toHaveBeenCalled();
});

test("an expired review cannot be approved even if a stale bridge offers a ticket", async () => {
  await openReview({}, diff, "2000-01-01T00:00:00Z");
  await screen.findByText("Approval expired");
  expect(screen.queryByText("Approve this diff…")).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(1);
});


test.each(["applied", "stale_target", "expired", "application_in_doubt", "unknown"])(
  "does not reopen a native review for MCP application state %s", async status => {
    await openReview({}, diff, undefined, { application_status: status, project_path: ready.project });
    await screen.findByText(ready.project);
    expect(screen.queryByText("Approve this diff…")).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });

test("rejects a project that differs from the native association", async () => {
  await openReview({}, diff, undefined, { project_path: "C:/other" });
  await screen.findByText(/Review mismatch/);
  expect(screen.queryByText("Approve this diff…")).toBeNull();
});

test("shows the public key for manual pairing without granting approval", async () => {
  await openReview({ status: "unpaired", public_key: "ephemeral" });
  await screen.findByText("ephemeral");
  expect(screen.queryByText("Approve this diff…")).toBeNull();
});

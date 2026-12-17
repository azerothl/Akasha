// @vitest-environment jsdom
import {cleanup,fireEvent,render,screen} from "@testing-library/react";
import {afterEach,expect,it,vi} from "vitest";
import {invoke} from "@tauri-apps/api/core";
import {OnboardingWizard} from "./OnboardingWizard";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: () => true }));
const mockedInvoke = vi.mocked(invoke);
afterEach(()=>{cleanup();localStorage.clear();mockedInvoke.mockReset();});
it("rechecks consumer edition after daemon recovery instead of completing the legacy setup",async()=>{
 let available=false;
 const fetchEndpoint=vi.fn(async(path:string)=>{
  if(!available)throw new Error("daemon starting");
  return{ok:true,status:200,text:JSON.stringify(path==="/api/privacy"?{consumer_beta_build:true,memory:{state:"encrypted",encrypted_at_rest:true}}:{models:[]})};
 });
 const props={locale:"fr" as const,daemonOk:false,fetchEndpoint,onComplete:vi.fn(),t:(key:string)=>key};
 const view=render(<OnboardingWizard {...props}/>);
 expect(await screen.findByText("Préparation du démarrage. En attente d’Akasha…")).toBeDefined();
 expect(localStorage.getItem("akasha_setup_wizard_done")).toBeNull();
 available=true;view.rerender(<OnboardingWizard {...props} daemonOk/>);
 expect(await screen.findByRole("heading",{name:"Préparer Akasha"})).toBeDefined();
 expect(localStorage.getItem("akasha_setup_wizard_done")).toBeNull();
});

function nextStep() {
  fireEvent.click(screen.getByRole("button", { name: "onboarding.next" }));
}

function openEmbeddedStep() {
  render(<OnboardingWizard locale="fr" daemonOk onComplete={vi.fn()} t={(key) => key} />);
  nextStep();
  nextStep();
}

it("skips model setup and the first-message test when no embedded backend was compiled", async () => {
  mockedInvoke.mockResolvedValue({ embedded_available: false, compiled_backends: [] });
  openEmbeddedStep();
  await screen.findByText("onboarding.embedded.unavailable");
  expect(screen.queryByRole("button", { name: "onboarding.embedded.download" })).toBeNull();
  nextStep();
  await screen.findByText("onboarding.calibrate.unavailable");
  nextStep();
  await screen.findByText("onboarding.firstMessage.noEngine");
  expect(screen.queryByRole("button", { name: "onboarding.firstMessage.run" })).toBeNull();
  expect(mockedInvoke.mock.calls.every(([command]) => command === "get_embedded_status")).toBe(true);
});

it("keeps the model picker and download action for a compiled backend without a model", async () => {
  mockedInvoke.mockImplementation(async (command) => {
    if (command === "get_embedded_status") return {
      embedded_available: false,
      compiled_backends: ["llama-cpp"],
      llama_cpp_compiled: true,
      gguf_present: false,
      action: "embedded-download",
    };
    if (command === "get_embedded_hardware") return {};
    if (command === "get_embedded_models") return {
      models: [{ id: "small", label: "Small" }, { id: "large", label: "Large" }],
    };
    if (command === "embedded_download_start") throw new Error("Download offline");
    throw new Error(`Unexpected command: ${command}`);
  });
  openEmbeddedStep();
  const picker = await screen.findByRole("combobox", { name: "onboarding.embedded.pickModel" });
  fireEvent.change(picker, { target: { value: "large" } });
  fireEvent.click(screen.getByRole("button", { name: "onboarding.embedded.download" }));
  await screen.findByText("Download offline");
  expect(mockedInvoke).toHaveBeenCalledWith("embedded_download_start", expect.objectContaining({ modelId: "large" }));
});

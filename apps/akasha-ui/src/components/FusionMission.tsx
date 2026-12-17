import { useEffect, useState } from "react";
import { buildExecutionSteps, type TaskEvent, type TaskListItem, type TodoStep } from "../tasks/buildExecutionSteps";
import { isTaskActiveStatus } from "../taskEvents";
import { taskStatus, taskTitle } from "../tasks/presentation";
import { redactDisplaySecrets } from "../utils/redactDisplay";

export type MissionDetails = { todos: TodoStep[]; events: TaskEvent[] };

type Props = {
  locale: "fr" | "en";
  task?: TaskListItem;
  tasks: TaskListItem[];
  simple: boolean;
  onLoad: (id: string) => Promise<MissionDetails>;
  onDetail: (id: string) => void;
  onTasks: () => void;
};

/** Mounted only while the mission view is open and keyed by the thread's current root task. */
export function FusionMission({ locale, task, tasks, simple, onLoad, onDetail, onTasks }: Props) {
  const en = locale === "en";
  const [detail, setDetail] = useState<MissionDetails | null>(null);
  const [failed, setFailed] = useState(false);
  const id = task?.id;
  const status = task?.status;
  useEffect(() => {
    if (!id) return;
    let disposed = false;
    let timer: number | undefined;
    async function refresh(taskId: string) {
      try {
        const data = await onLoad(taskId);
        if (!disposed) {
          setDetail(data);
          setFailed(false);
        }
      } catch {
        if (!disposed) setFailed(true);
      }
      if (!disposed && status && isTaskActiveStatus(status)) {
        timer = window.setTimeout(() => void refresh(taskId), 5000);
      }
    }
    void refresh(id);
    return () => { disposed = true; window.clearTimeout(timer); };
  }, [id, status, onLoad]);

  const { steps } = buildExecutionSteps(
    simple ? [] : detail?.events ?? [], simple ? [] : tasks, id, detail?.todos ?? [],
  );
  const done = steps.filter(step => step.status === "done" || step.status === "completed").length;
  return (
    <section className="fusion-mission-detail" aria-label={en ? "Current conversation" : "Discussion actuelle"}>
      {task ? <>
        <h3>{redactDisplaySecrets(taskTitle(task.label, en ? "Current request" : "Demande en cours"))}</h3>
        <div className="fusion-progress-heading">
          <span>{taskStatus(task.status, locale)}</span>
          {steps.length > 0 && <span>{done} / {steps.length}</span>}
        </div>
        {steps.length > 0 && <>
          <div className="fusion-progress" aria-hidden="true">
            {steps.map(step => <span key={step.key} data-state={step.status} />)}
          </div>
          <ol>{steps.map(step => {
            const title = redactDisplaySecrets(taskTitle(step.title, en ? "Step" : "Étape"));
            return (
              <li key={step.key} data-state={step.status}>
                {step.childTaskId
                  ? <button type="button" onClick={() => onDetail(step.childTaskId!)}>{title}</button>
                  : <strong>{title}</strong>}
                <small>{taskStatus(step.status === "done" ? "completed" : step.status, locale)}</small>
              </li>
            );
          })}</ol>
        </>}
        {failed && <p role="status">{en ? "Steps unavailable. Open the task for details." :
          "Étapes indisponibles. Ouvrez la tâche pour consulter les détails."}</p>}
        <button type="button" className="btn-secondary" onClick={() => onDetail(task.id)}>
          {en ? "Open task" : "Ouvrir la tâche"}
        </button>
      </> : <>
        <h3>{en ? "No task in this conversation" : "Aucune tâche dans cette discussion"}</h3>
        <p>{en ? "Give Akasha an instruction in the chat to follow its progress here." :
          "Donnez une consigne à Akasha dans la discussion pour suivre son avancement ici."}</p>
        <button type="button" className="btn-secondary" onClick={onTasks}>{en ? "All tasks" : "Toutes les tâches"}</button>
      </>}
    </section>
  );
}

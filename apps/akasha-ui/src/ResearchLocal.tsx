import type { NoteMeta, NoteDocument } from "./notesApi";
import { useMemo, useState } from "react";

export type LocalDoc = { name: string; text: string };
export type LocalMatch = {
    analysis?: { kind?: "fact"|"excerpt"; evidence?: string; interpretation: string; limit: string; url: string };
    unavailable?: boolean;
    name: string;
    paragraph: number;
    text: string;
    section: number;
};
function terms(text: string) {
    return new Set(
        text
            .toLowerCase()
            .normalize("NFD")
            .replace(/\p{M}/gu, "")
            .match(/[\p{L}\d]{4,}/gu)
            ?.filter(
                (t) =>
                    !"avec pour dans sont cette plus leur nous vous tout tous entre comme sans aussi autre lors apres tres fait cela peut alors elles donc quels quelle comment that this from have with into"
                        .split(" ")
                        .includes(t),
            )
            .map((t) => t.replace(/s$/, "")),
    );
}
// Lexical proximity is only a reading aid. It never certifies a claim.
export function nearbyExcerpt(text:string, dossier?:import("./ResearchEvidence").Dossier) {
    if (!dossier) return;
    const tokens = terms(text);
    let best: {url:string; excerpt:string; score:number} | undefined;
    for(const fact of dossier.facts) {
        const url=dossier.sources[fact.source]?.url;
        if(!url || !/^https?:\/\//i.test(url)) continue;
        const shared=[...terms(fact.excerpt)].filter(t=>tokens.has(t) && /\p{L}/u.test(t));
        if(shared.length<2 || !shared.some(t=>t.length>=5))continue;
        if (!best || shared.length>best.score) best={url,excerpt:fact.excerpt,score:shared.length};
    }
    return best;
}
export function localMatches(
    docs: LocalDoc[],
    sections: { body: string; title?: string | null }[],
) {
    const chapters = sections.map(({ body, title }, section) => {
        const words = terms(body.replace(/https?:\/\/\S+/g, ""));
        return { section, words, heading: terms(title ?? "") };
    });
    const result: LocalMatch[] = [];
    for (const doc of docs) {
        const hits = doc.text
            .split(/\r?\n/)
            .flatMap((text, i) => {
                if (!text.trim()) return [];
                const tokens = [...terms(text.slice(0, 600))];
                if (tokens.length < 2) return [];
                const scores = chapters
                    .map(({ section, words, heading }) => {
                        const common = tokens.filter((t) => words.has(t));
                        return {
                            section,
                            score:
                                common.length < 2
                                    ? 0
                                    : common.length +
                                      2 *
                                          common.filter((t) => heading.has(t))
                                              .length,
                        };
                    })
                    .sort((a, b) => b.score - a.score);
                const best = scores[0];
                return best?.score
                    ? [
                          {
                              ...best,
                              name: doc.name,
                              paragraph: i + 1,
                              text:
                                  text.slice(0, 600) +
                                  (text.length > 600 ? "…" : ""),
                          },
                      ]
                    : [];
            })
            .sort((a, b) => b.score - a.score);
        if (hits.length) {
            const { name, paragraph, text, section } = hits[0];
            result.push({ name, paragraph, text, section });
        } else
            result.push({
                name: doc.name,
                paragraph: 0,
                text: "",
                section: -1,
            });
    }
    return result;
}

// No free-form tokens cross this boundary, even for hostile documents.
const axes = [
    [
        "temperature",
        "effet de la température",
        /°[cf]\b|température|temperature|thermiqu/iu,
    ],
    [
        "prediction",
        "prévision et facteurs locaux",
        /prédi|prév|predict|forecast/iu,
    ],
    [
        "observation",
        "conditions et méthodes d’observation",
        /observ|photo|visible|camera|œil|image/iu,
    ],
    [
        "measurement",
        "méthodes de mesure et précision",
        /mesur|précis|exact|measure|accuracy|[0-9]\s*(?:%|m\b|kg\b)/iu,
    ],
    [
        "duration",
        "durée et évolution dans le temps",
        /durée|secondes?|minutes?|\bmin\b|temps|duration/iu,
    ],
    [
        "comparison",
        "comparaison expérimentale et facteurs de variation",
        /compar|écart|différen|identique|versus/iu,
    ],
    [
        "uncertainty",
        "limites et incertitudes",
        /incert|limite|hypoth|doute|biais/iu,
    ],
    ["cost", "coûts et limites", /coût|prix|tarif|budget|cost/iu],
    [
        "compatibility",
        "compatibilité et contraintes techniques",
        /compatib|interopér|contrainte/iu,
    ],
] as const;
export function publicAxes(docs: LocalDoc[], topic: string) {
    const excerpts = localMatches(docs, [{ body: topic }]).filter(
        (m) => m.section === 0,
    );
    return axes
        .filter(([, , pattern]) => excerpts.some((m) => pattern.test(m.text)))
        .slice(0, 2);
}
export function FocusPicker({
    docs,
    topic,
    disabled,
    selected,
    change,
    en,
}: {
    docs: LocalDoc[];
    topic: string;
    disabled: boolean;
    selected: string[];
    change: (axes: string[]) => void;
    en: boolean;
}) {
    const options = useMemo(() => publicAxes(docs, topic), [docs, topic]);
    if (!options.length) return null;
    return (
        <fieldset className="research-focus" disabled={disabled}>
            <legend>
                {en
                    ? "Suggested Web research angles"
                    : "Pistes de recherche Web proposées"}
            </legend>
            <p>
                {en
                    ? "Only checked public terms are combined with your public question."
                    : "Seules les pistes cochées seront ajoutées à votre question publique. Les extraits et noms de fichiers restent privés."}
            </p>
            {options.map(([id, label]) => (
                <label key={id}>
                    <input
                        type="checkbox"
                        checked={selected.includes(id)}
                        onChange={(e) =>
                            change(
                                e.target.checked
                                    ? [...selected, id]
                                    : selected.filter((s) => s !== id),
                            )
                        }
                    />
                    {label}
                </label>
            ))}
        </fieldset>
    );
}

export function LocalPicker({
    analyze,
    setAnalyze,
    en,
    disabled,
    docs,
    change,
    busy,
    fetchEndpoint,
}: {
    analyze: boolean;
    setAnalyze: (on: boolean) => void;
    fetchEndpoint: (path: string) => Promise<{ ok: boolean; text: string }>;
    en: boolean;
    disabled: boolean;
    docs: LocalDoc[];
    change: (docs: LocalDoc[]) => void;
    busy: (v: boolean) => void;
}) {
    const [error, setError] = useState(false);
    const [notes, setNotes] = useState<NoteMeta[]>();
    const [noteError, setNoteError] = useState(false);
    async function loadNote(id?: string) {
        busy(true);
        setNoteError(false);
        try {
            const response = await fetchEndpoint(
                id ? "/api/notes/" + encodeURIComponent(id) : "/api/notes",
            );
            if (!response.ok) throw Error();
            if (!id) {
                setNotes(JSON.parse(response.text).notes ?? []);
                return;
            }
            const note: NoteDocument = JSON.parse(response.text);
            if (!note.content.trim() || note.content.length > 1000000)
                throw Error();
            change([
                ...docs,
                { name: note.title.trim() || id, text: note.content },
            ]);
        } catch {
            setNoteError(true);
        } finally {
            busy(false);
        }
    }
    return (
        <details>
            <summary>
                {en ? "Local notes and files" : "Notes et fichiers locaux"} (
                {docs.length})
            </summary>
            <p>
                {en
                    ? "Matching excerpts appear in the report, history and exports. Keep the search open until it finishes. Files stay on this device."
                    : "Les passages pertinents apparaissent dans le rapport, son historique et ses exports. Gardez la recherche ouverte jusqu’à la fin. Les fichiers restent sur cet appareil."}
            </p>
            <label>
                {docs.length > 0 && (
                    <>
                        <input
                            type="checkbox"
                            checked={analyze}
                            disabled={disabled}
                            onChange={(event) =>
                                setAnalyze(event.target.checked)
                            }
                        />
                        {en
                            ? "Have local Ollama compare matching excerpts with web findings after search. The analysis is saved in history and exports."
                            : "Faire analyser les extraits pertinents par Ollama local après la recherche Web. L’analyse figurera dans l’historique et les exports."}
                    </>
                )}
            </label>
            <label>
                {en ? "Note" : "Note personnelle"}
                <textarea
                    disabled={disabled}
                    rows={3}
                    maxLength={20000}
                    value={docs.find((d) => !d.name)?.text ?? ""}
                    onChange={(e) =>
                        change([
                            ...docs.filter((d) => d.name),
                            ...(e.target.value.trim()
                                ? [{ name: "", text: e.target.value }]
                                : []),
                        ])
                    }
                />
            </label>
            <button
                type="button"
                className="btn-secondary"
                disabled={disabled}
                onClick={() => void loadNote()}
            >
                {en ? "Browse Akasha notes" : "Parcourir les notes Akasha"}
            </button>
            {notes && (
                <label>
                    {en ? "Add a note" : "Ajouter une note"}
                    <select
                        value=""
                        disabled={
                            disabled ||
                            !notes.length ||
                            docs.filter((d) => d.name).length >= 5
                        }
                        onChange={(e) => void loadNote(e.target.value)}
                    >
                        <option value="" disabled>
                            {notes.length
                                ? en
                                    ? "Select…"
                                    : "Choisir…"
                                : en
                                  ? "No notes"
                                  : "Aucune note"}
                        </option>
                        {notes.map((n) => (
                            <option key={n.id} value={n.id}>
                                {n.title || n.id}
                            </option>
                        ))}
                    </select>
                </label>
            )}
            {noteError && (
                <p role="alert">
                    {en
                        ? "Could not read notes. Check availability and size."
                        : "Lecture impossible. Vérifiez la disponibilité et la taille de la note."}
                </p>
            )}
            <label>
                {en ? "Attach files" : "Joindre des documents"} (5 × 1 Mo, TXT,
                MD, CSV)
                <input
                    type="file"
                    multiple
                    accept=".md,.txt,.csv"
                    disabled={disabled}
                    onChange={async (e) => {
                        const files = Array.from(e.target.files ?? []);
                        e.target.value = "";
                        busy(true);
                        setError(false);
                        try {
                            if (
                                files.length +
                                    docs.filter((d) => d.name).length >
                                5
                            )
                                throw Error();
                            const loaded = await Promise.all(
                                files.map(async (f) => {
                                    if (
                                        f.size > 1000000 ||
                                        !/\.(txt|md|csv)$/i.test(f.name)
                                    )
                                        throw Error();
                                    const text = await f.text();
                                    if (!text.trim() || text.includes("\0"))
                                        throw Error();
                                    return { name: f.name, text };
                                }),
                            );
                            change([...docs, ...loaded]);
                        } catch {
                            setError(true);
                        } finally {
                            busy(false);
                        }
                    }}
                />
            </label>
            {error && (
                <p role="alert">
                    {en
                        ? "Check format, size and number of files."
                        : "Vérifiez le format, la taille et le nombre de fichiers."}
                </p>
            )}
            {docs.map(
                (d, i) =>
                    d.name && (
                        <div key={i}>
                            {d.name}{" "}
                            <button
                                type="button"
                                disabled={disabled}
                                onClick={() =>
                                    change(docs.filter((x) => x !== d))
                                }
                            >
                                {en ? "Remove" : "Retirer"}
                            </button>
                        </div>
                    ),
            )}
        </details>
    );
}

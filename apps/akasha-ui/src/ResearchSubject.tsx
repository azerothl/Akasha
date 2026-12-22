import pictograms from "emojibase-data/fr/compact.json";
import type { ResearchReportMeta } from "./researchReportExport";
import type { reportSections } from "./ResearchEvidence";

type Sections = ReturnType<typeof reportSections>;
type Point = NonNullable<ResearchReportMeta["visual_points"]>[number];

// Index standard pictograms by their literal label, without subject-specific assets.
const icons = new Map(
    pictograms
        .filter((p) => p.group != null && p.group >= 3 && p.group <= 7)
        .map((p) => [p.label.toLowerCase(), p.unicode]),
);
export function picture(text: string) {
    const words = text.toLowerCase().match(/\p{L}+/gu) ?? [];
    for (const size of [3, 2, 1]) {
        for (let i = 0; i + size <= words.length; i++) {
            const label = words.slice(i, i + size).join(" ");
            if (label.length < 4) continue;
            const icon = icons.get(label) ?? icons.get(label.replace(/s$/, ""));
            if (icon) return icon;
        }
    }
}

// Conservative French fallback for simple declarative clauses only. No
// paraphrasing, truncation or assumption that successive sentences are linked.
function splitClause(sentence: string) {
    const text = sentence.replace(/\.$/, "");
    const parts = text.match(
        /^((?:Les? |La |L['’]|Une? |Des |Ce |Cette |Ces )[^,;:]{2,52}?) ((?:s['’])?[\p{L}]+(?:ent|it|te|se|me|le|re|ue|ge|pe|de|ne|ce)|est|sont|a|ont|agit|permet|peut \p{L}+|peuvent \p{L}+) ((?:une? |les? |la |l['’]|du |de |des |en |au |aux |sur |dans |comme |que |par |à |vers |leur |son |sa |plus |moins ).{3,148})$/iu,
    );
    if (!parts || /(?:ique|able|elle|aire|ale|ante|iste|ière)$/i.test(parts[2]) || /\b(ne|pas|qui|que|dont|sans|si)\b/i.test(parts[1])) return;
    return parts.slice(1);
}

export function subjectPoints(
    sections: Sections,
    meta?: ResearchReportMeta,
): Point[] {
    const seen = new Set<string>();
    const points: Point[] = [];
    for (const s of sections) {
        if (!s.cited.length) continue;
        const picked =
            meta?.visual_points?.filter(
                (p) =>
                    p.sentence &&
                    p.label &&
                    s.body.includes(p.sentence) &&
                    s.cited.some((c) => c.url === p.url) &&
                    p.sentence.toLowerCase().includes(p.label.toLowerCase()),
            ) ?? [];
        for (const point of picked) {
            if (!seen.has(point.sentence)) points.push(point);
            seen.add(point.sentence);
        }
        if (picked.length || !s.title) continue;
        for (const line of s.body.split("\n")) {
            if (!line.includes(" [S") || line.startsWith("|")) continue;
            const sentence = line.split(" [S")[0].split(". ")[0].trim();
            if (
                /^(?:les? (?:documents?|sources?|études? fournies?)|aucune? (?:donnée|source)|the (?:sources|documents))\b/i.test(
                    sentence,
                )
            )
                continue;
            const url = s.cited.find((c) => line.includes(c.url))?.url;
            if (
                url &&
                sentence.length >= 24 &&
                sentence.length <= 280 &&
                !seen.has(sentence)
            ) {
                points.push({
                    label: s.title.replace(/^\d+[.)]\s*/, ""),
                    sentence,
                    url,
                });
                seen.add(sentence);
                break;
            }
        }
    }
    return points
        .slice(0, 8)
        .map((p) => ({
            ...p,
            icon: p.icon || picture(p.label),
            relation: p.relation ?? splitClause(p.sentence),
        }));
}

// Draw a bipartite graph. A line means a term occurs in a cited passage,
// never that one chapter causes another.
function vocabulary(text: string) {
    const words = text.toLowerCase().match(/[\p{L}]{4,}/gu) ?? [];
    const stop = new Set(
        "alors possible chaque plusieurs entre environ trois dont temps peut faire ainsi après autre autres aussi avec avant avoir cette comme dans depuis dont elle elles entre être fait fois grâce leurs lorsque mais même moins notamment nous plus pour quand sans selon sont sous souvent tous tout toute très vers vous alors celui chaque deux peut peuvent permet exemple trois parce donc pendant that this with from when which more also their some only they these will have".split(
            " ",
        ),
    );
    const phrases = text.toLowerCase().match(/\p{L}{4,} \p{L}{4,}/gu) ?? [];
    return new Set([
        ...words.filter((w) => !stop.has(w)),
        ...phrases.filter((t) => t.split(" ").every((w) => !stop.has(w))),
    ]);
}

export function SubjectFigure({
    sections,
    meta,
    en,
}: {
    sections: Sections;
    meta?: ResearchReportMeta;
    en: boolean;
}) {
    const points = subjectPoints(sections, meta);
    const rows = sections
        .flatMap((s, i) => {
            const point = points.find((p) => s.body.includes(p.sentence));
            const text = s.body
                .split("\n")
                .filter((l) => s.cited.some((c) => l.includes(c.url)))
                .join(" ")
                .replace(/\[[^\]]*\]\(.*?\)/g, "");
            return s.title && text
                ? [
                      {
                          point,
                          i,
                          title: s.title.replace(/^\d+[.)]\s*/, ""),
                          terms: vocabulary(text),
                      },
                  ]
                : [];
        })
        .slice(0, 6);
    if (rows.length < 2) return null;
    const terms = Array.from(new Set(rows.flatMap((r) => [...r.terms])))
        .map((word) => {
            const links = rows.flatMap((row, i) =>
                row.terms.has(word) ? [i] : [],
            );
            return {
                word,
                links,
                center: links.reduce((a, b) => a + b, 0) / links.length,
            };
        })
        .filter((t) => t.links.length > 1)
        .sort(
            (a, b) =>
                b.links.length - a.links.length ||
                Number(b.word.includes(" ")) - Number(a.word.includes(" ")) ||
                b.word.length - a.word.length,
        )
        .filter(
            (t, i, all) =>
                all.findIndex((v) => v.links.join() === t.links.join()) === i,
        )
        .slice(0, 5)
        .sort((a, b) => a.center - b.center);
    const colors = ["#096d67", "#964518", "#325d9e", "#833c76", "#466922"];
    if (!terms.length) return null;
    const height = Math.max(rows.length, terms.length) * 78;
    return (
        <figure className="rr-topic">
            <figcaption>{en ? "Concept map" : "Carte des notions"}</figcaption>
            {!!terms.length && (
                <>
                    <p>
                        {en
                            ? "Each line connects a term to a chapter that mentions it."
                            : "Chaque trait relie une notion aux chapitres qui la mentionnent."}
                    </p>
                    <div className="rr-network" style={{ minHeight: height }}>
                        <div>
                            {terms.map(({ word }, j) => (
                                <strong
                                    key={word}
                                    style={{ background: colors[j] }}
                                >
                                    {word}
                                </strong>
                            ))}
                        </div>
                        <svg
                            viewBox="0 0 100 100"
                            preserveAspectRatio="none"
                            aria-hidden="true"
                        >
                            {terms.map(({ word, links }, j) =>
                                links.map((i) => {
                                    const y = (100 * (j + 0.5)) / terms.length,
                                        z = (100 * (i + 0.5)) / rows.length;
                                    return (
                                        <path
                                            key={word + i}
                                            d={
                                                "M0 " +
                                                y +
                                                " C50 " +
                                                y +
                                                " 50 " +
                                                z +
                                                " 100 " +
                                                z
                                            }
                                            stroke={colors[j]}
                                            strokeWidth="2"
                                            fill="none"
                                            vectorEffect="non-scaling-stroke"
                                        />
                                    );
                                }),
                            )}
                        </svg>
                        <div>
                            {rows.map(({ i, title, point, terms: words }) => (
                                <a href={"#part-" + i} key={i}>
                                    {point?.icon} {title}
                                    <small>
                                        {terms
                                            .filter((t) => words.has(t.word))
                                            .map((t) => t.word)
                                            .join(" · ")}
                                    </small>
                                </a>
                            ))}
                        </div>
                    </div>
                </>
            )}
        </figure>
    );
}

function Excerpts({ points }: { points: Point[] }) {
    return (
        <div className="rr-branches">
            {points.map((p, j) => (
                <div key={j} className="rr-branch">
                    <strong>
                        {p.icon} {p.label}
                    </strong>
                    <div>
                        {p.sentence.replace(/([^.!?])$/, "$1.")}{" "}
                        <a href={p.url} target="_blank" rel="noreferrer">
                            ↗ {p.url.split("/")[2]}
                        </a>
                    </div>
                </div>
            ))}
        </div>
    );
}

export function RelationFigure({
    points,
    en,
}: {
    points: Point[];
    en: boolean;
}) {
    const rows = points
        .filter(
            (p) =>
                p.relation?.length === 3 &&
                p.relation.join(" ") === p.sentence.replace(/\.$/, ""),
        )
        .filter(
            (p, i, all) =>
                !all.slice(0, i).some((prev) => {
                    if (prev.relation![0] !== p.relation![0]) return false;
                    const words = vocabulary(prev.sentence);
                    return (
                        [...vocabulary(p.sentence)].filter((w) => words.has(w))
                            .length >= 3
                    );
                }),
        );
    if (!rows.length)
        return points.length >= 2 ? (
            <figure className="rr-topic">
                <figcaption>
                    {en ? "Key ideas explained" : "Les notions expliquées"}
                </figcaption>
                <Excerpts points={points} />
            </figure>
        ) : null;
    return (
        <figure className="rr-topic">
            <figcaption>
                {en ? "Relationships in detail" : "Les mécanismes en détail"}
            </figcaption>
            {rows.map((p, i) => (
                <div className="rr-relation" key={i}>
                    <strong>
                        <span aria-hidden="true" className="rr-pictogram">
                            {picture(p.relation![0]) || p.icon}
                        </span>{" "}
                        {p.relation![0]}
                    </strong>
                    <span>
                        {p.relation![1]}{" "}

                    </span>
                    <div>
                        {p.relation![2]}{" "}
                        <a href={p.url} target="_blank" rel="noreferrer">
                            ↗ {p.url.split("/")[2]}
                        </a>
                    </div>
                </div>
            ))}
        </figure>
    );
}

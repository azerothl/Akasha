import type { ResearchReportMeta } from "./researchReportExport";
import { fieldPlan, prepareFields } from "./ResearchFields";

type Source = ResearchReportMeta["sources"][number];

// Prefer cited artwork. Use a second publisher illustration only when
// the page title or URL shares subject terms with the nearby paragraph.
export function articlePhotos(
    parts: { i: number; title?: string; body: string; cited: Source[] }[],
    sources: Source[],
    hasCover: boolean,
) {
    const terms = (s: string) =>
        new Set(
            s
                .toLowerCase()
                .normalize("NFD")
                .replace(/\p{M}/gu, "")
                .split(/[^a-z0-9]+/)
                .filter(
                    (w) =>
                        w.length >= 5 &&
                        ![
                            "https",
                            "source",
                            "article",
                            "cette",
                            "entre",
                            "comme",
                            "autre",
                            "ainsi",
                            "leurs",
                            "elles",
                            "selon",
                        ].includes(w),
                )
                .map((w) => w.replace(/s$/, "")),
        );
    const available = sources.filter(
        (s) =>
            s.og_image?.startsWith("https://") &&
            !/opengraph\.githubassets|scholar\.google|og-default|favicon|logo[._-]|avatar/i.test(
                s.og_image,
            ),
    );
    const used = new Set<string>();
    const pick = (s: Source) => {
        used.add(s.og_image!);
        return s;
    };
    const first = available.find((s) => parts.some((p) => p.cited.includes(s)));
    const hero = !hasCover && first ? pick(first) : undefined;
    const photos = new Map<number, Source>();
    for (const p of parts) {
        if (!p.title || photos.size >= 4) continue;
        const words = terms(
            p.title + " " + p.body.replace(/https?:\/\/\S+/g, ""),
        );
        const matches = available
            .filter((s) => !used.has(s.og_image!))
            .map((s) => {
                const hits = [...terms(s.title + " " + s.url)].filter((w) =>
                    words.has(w),
                ).length;
                return {
                    s,
                    score: p.cited.includes(s)
                        ? 10 + hits
                        : hits >= 2
                          ? hits
                          : 0,
                };
            })
            .sort((a, b) => b.score - a.score);
        if (matches[0]?.score) photos.set(p.i, pick(matches[0].s));
    }
    return { hero, photos };
}

export function Photo({ source }: { source: Source }) {
    if (
        !source.og_image?.startsWith("https://") ||
        !source.url.match(/^https?:\/\//i)
    )
        return null;
    return (
        <figure className="rr-photo">
            <a href={source.url} target="_blank" rel="noreferrer">
                <img
                    loading="lazy"
                    referrerPolicy="no-referrer"
                    src={source.og_image}
                    alt={
                        source.title === source.url
                            ? source.url.split("/")[2]
                            : source.title
                    }
                    onError={(e) => {
                        e.currentTarget.closest("figure")!.hidden = true;
                    }}
                />
            </a>
            <figcaption>
                {source.title !== source.url && source.title + " · "}
                {source.url.split("/")[2]}
            </figcaption>
        </figure>
    );
}

export function fieldIllustration(meta?: ResearchReportMeta) {
    const m = meta?.motion;
    if (
        m &&
        (m.mode === "flow" || m.mode === "coupled") &&
        meta?.sources.some((s) => s.url === m.url) &&
        fieldPlan(prepareFields(m, meta.user_question))
    )
        return prepareFields(m, meta.user_question);
}
export function Snapshots({
    meta,
    en,
    cover = false,
}: {
    meta?: ResearchReportMeta;
    en: boolean;
    cover?: boolean;
}) {
    const m = fieldIllustration(meta);
    if (!m) return null;
    const flow = m.mode === "flow";
    return (
        <figure className="rr-plates">
            <div
                style={{
                    display: "grid",
                    gridTemplateColumns: cover ? "1fr 1fr" : "repeat(3,1fr)",
                    gap: 3,
                }}
            >
                {(cover ? [35, 100] : [0, 50, 100]).map((frame, i) => {
                    const layer = cover && i === 1 && !flow ? "v" : "u";
                    const time = ((frame * m.duration) / 100).toLocaleString(
                        en ? "en" : "fr",
                        { maximumFractionDigits: 2 },
                    );
                    return (
                        <div key={frame}>
                            <canvas
                                data-field-frame={cover && !flow ? 0 : frame}
                                data-layer={layer}
                                width="480"
                                height="480"
                                role="img"
                                aria-label={m.title}
                            />
                            <small>
                                {cover && !flow
                                    ? layer.toUpperCase() + " · " + "0" + " s"
                                    : time + " s"}
                            </small>
                        </div>
                    );
                })}
            </div>
            <figcaption>
                {flow
                    ? en
                        ? "Velocity field. Arrows show local flow direction."
                        : "Champ de vitesse. Les flèches indiquent la direction locale du courant."
                    : cover
                      ? en
                          ? "Initial distributions of the two fields"
                          : "Répartition initiale des deux champs"
                      : en
                        ? "Evolution of field U"
                        : "Évolution du champ U"}{" "}
                · {en ? "Numerical illustration" : "Simulation illustrative"}
            </figcaption>
        </figure>
    );
}

export function ArticleHeader({
    topic,
    meta,
    en,
    photo,
    inlineTitle,
}: {
    topic: string;
    meta?: ResearchReportMeta;
    en: boolean;
    photo?: Source;
    inlineTitle: boolean;
}) {
    const title =
        meta?.report_title?.trim() || topic.split(/https?:\/\//)[0].trim();
    const labels = [
        ...new Set(
            meta?.edges
                ?.flatMap((e) => [e.from, e.to])
                .filter((t) => t.length <= 30) ?? [],
        ),
    ].slice(0, 3);
    return (
        <header className="rr-mast">
            {inlineTitle && (
                <>
                    <small>
                        AKASHA ·{" "}
                        {Math.max(1, Math.ceil((meta?.word_count || 0) / 220))}{" "}
                        min
                    </small>
                    <h1>{title}</h1>
                </>
            )}
            {fieldIllustration(meta) ? (
                <Snapshots meta={meta} en={en} cover />
            ) : photo ? (
                <Photo source={photo} />
            ) : (
                <svg
                    className="rr-art"
                    viewBox="0 0 800 300"
                    role="img"
                    aria-label={title}
                >
                    <rect width="800" height="300" fill="#10263b" />
                    {Array.from({ length: 42 }, (_, i) => (
                        <path
                            key={i}
                            d={`M-12 ${40 + i * 6} C180 ${-100 + i * 9},240 ${400 - i * 8},405 ${100 + i * 3} S650 ${20 + i * 9} 820 ${140 + i * 4}`}
                            stroke={i % 4 ? "#46c9bd" : "#ffbb6c"}
                            strokeWidth={i % 4 ? 1 : 2}
                            opacity=".55"
                            fill="none"
                        />
                    ))}
                    {labels.map((t, i) => (
                        <g
                            key={t}
                            transform={`translate(${142 + 258 * i} ${[90, 191, 112][i]})`}
                        >
                            <rect
                                x="-120"
                                y="-24"
                                width="240"
                                height="48"
                                rx="24"
                                fill="#10263b"
                                stroke="#7ee5d5"
                            />
                            <text
                                fill="white"
                                textAnchor="middle"
                                y="6"
                                fontSize={Math.min(18, 340 / t.length)}
                            >
                                {t}
                            </text>
                        </g>
                    ))}
                </svg>
            )}
        </header>
    );
}
export function ArticleSources({
    meta,
    en,
}: {
    meta?: ResearchReportMeta;
    en: boolean;
}) {
    if (!meta?.sources.length) return null;
    return (
        <footer className="rr-biblio">
            <h2>{en ? "Sources" : "Sources et références"}</h2>
            <ol>
                {meta.sources.map(
                    (s, i) =>
                        /^https?:\/\//i.test(s.url) && (
                            <li key={i}>
                                <a
                                    href={s.url}
                                    target="_blank"
                                    rel="noreferrer"
                                >
                                    {s.title || s.url}
                                </a>
                                <small> · {s.url.split("/")[2]}</small>
                            </li>
                        ),
                )}
            </ol>
        </footer>
    );
}

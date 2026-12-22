import { useId } from "react";
import type { ResearchReportMeta } from "./researchReportExport";
import { picture } from "./ResearchSubject";

type Links = NonNullable<ResearchReportMeta["edges"]>;

// A vocabulary of drawing primitives, independent of the question and graph order.
// Icons encode nouns only. The caption carries the actual claim, including caveats.
function motif(label: string): import("react").ReactNode {
    const s = label.toLowerCase();
    const ticks = Array.from({ length: 12 }, (_, i) => i);
    if (/orbite elliptique|ellipse/.test(s))
        return (
            <g transform="rotate(-20)">
                <ellipse
                    rx="55"
                    ry="33"
                    stroke="#92dbe7"
                    fill="none"
                    strokeWidth="2"
                    strokeDasharray="5 3"
                />
                <circle cx="-44" r="7" fill="#ffc568" />
                <circle cx="55" r="6" fill="#dbe8f6" />
            </g>
        );
    if (/sucres?|cristaux/.test(s))
        return (
            <g>
                {[-24, 22, 0].map((x, i) => (
                    <g
                        key={i}
                        transform={`translate(${x} ${i === 2 ? -24 : 16})`}
                    >
                        <path fill="#fff" d="M-19 -9 0 -19 19 -9 0 1Z" />
                        <path fill="#bbdce9" d="M-19 -9 0 1V23L-19 13Z" />
                        <path fill="#79accc" d="M19 -9 0 1V23L19 13Z" />
                    </g>
                ))}
            </g>
        );
    if (/^force\b/.test(s))
        return <path fill="#88dfdb" d="M-51 -5H18V-18L51 0 18 18V5H-51Z" />;
    const pair = s.split(/\s+(?:\+|et)\s+/);
    if (pair.length === 2) {
        const left = motif(pair[0]),
            right = motif(pair[1]);
        if (left && right)
            return (
                <g>
                    <g transform="translate(-32 0) scale(.54)">{left}</g>
                    <g transform="translate(32 0) scale(.54)">{right}</g>
                </g>
            );
    }
    if (/angle droit|perpendiculaire|quadrature/.test(s))
        return (
            <g stroke="#7ee5d1" strokeWidth="3" fill="none">
                <path d="M-30 -35V30H35 M-17 30V17H-30" />
                <circle cx="-30" cy="-35" r="9" fill="#ffc568" />
                <circle cx="35" cy="30" r="9" fill="#dbe8f6" />
                <circle cx="-30" cy="30" r="7" fill="#4477ac" />
            </g>
        );
    if (/alignement|alignés|axe commun/.test(s))
        return (
            <g>
                <path stroke="#7ee5d1" strokeDasharray="4 3" d="M-62 0H62" />
                {[-44, 0, 44].map((x, i) => (
                    <circle
                        key={x}
                        cx={x}
                        r={13}
                        fill={["#ffc568", "#4477ac", "#dbe8f6"][i]}
                    />
                ))}
            </g>
        );
    if (/distance|écart|longueur/.test(s))
        return (
            <g stroke="#7ee5d1" strokeWidth="3">
                <path d="M-47 -20V20M47 -20V20 M-47 0H47" />
                {ticks.slice(0, 9).map((i) => (
                    <path key={i} d={`M${(i - 4) * 9.4} 0v9`} />
                ))}
            </g>
        );
    if (/attraction|attir|gravita/.test(s))
        return (
            <g fill="#7ee5d1">
                <circle cx="-41" r="16" />
                <circle cx="41" r="16" />
                <path d="M-22 -2h11v-6l9 8-9 8v-6h-11z M22 -2h-11v-6l-9 8 9 8v-6h11z" />
            </g>
        );
    if (/atome|électron|atomique/.test(s))
        return (
            <g stroke="#93d5ff" fill="none" strokeWidth="2">
                <circle r="9" fill="#ffb562" />
                {[0, 60, 120].map((a) => (
                    <g key={a} transform={`rotate(${a})`}>
                        <ellipse rx="48" ry="15" />
                        <circle cx="48" r="4" fill="white" />
                    </g>
                ))}
            </g>
        );
    if (/vent|courant|flux/.test(s))
        return (
            <g stroke="#96e6ed" strokeLinecap="round" strokeWidth="3">
                {[-25, 0, 25].map((y) => (
                    <g key={y} transform={`translate(${y / 3} ${y})`}>
                        <path d="M-38 0h44 M15 0h8 M32 0h1" />
                        <circle cx="40" r="4" fill="#ffc568" />
                    </g>
                ))}
            </g>
        );
    if (/soleil|étoile|rayonnement/.test(s))
        return (
            <g fill="#ffc568">
                {ticks.map((i) => (
                    <path
                        key={i}
                        transform={`rotate(${i * 30})`}
                        d="M-3 -38 L0 -53 L3 -38 Z"
                    />
                ))}
                <circle r="33" />
                <path
                    d="M-28 0 Q-10 -25 6 -8 T29 -4 M-18 17 Q0 4 18 18"
                    fill="none"
                    stroke="#e48936"
                    strokeWidth="5"
                />
            </g>
        );
    if (/lune|satellite naturel/.test(s))
        return (
            <g fill="#94a9c3">
                <circle r="39" fill="#dbe8f6" />
                <circle cx="-16" cy="-12" r="11" />
                <circle cx="11" cy="16" r="13" />
                <circle cx="19" cy="-15" r="6" />
            </g>
        );
    if (/champ magnétique|magnét/.test(s))
        return (
            <g stroke="#7ee5d1" fill="none" strokeWidth="2">
                {[-1, 1].map((side) => (
                    <g key={side} transform={`scale(${side} 1)`}>
                        {[26, 46, 68].map((w) => (
                            <path key={w} d={`M0 -22 C${w} -74 ${w} 74 0 22`} />
                        ))}
                    </g>
                ))}
                <circle r="19" fill="#4477ac" />
            </g>
        );
    if (/gaz|bulles?|dioxyde|co[₂2]|oxygène|azote|particule/.test(s))
        return (
            <g stroke="#86dfed" strokeWidth="2">
                {ticks.map((i) => (
                    <g
                        key={i}
                        transform={`translate(${((i * 37) % 77) - 38} ${((i * 17) % 83) - 41})`}
                    >
                        <circle r={5 + (i % 5)} fill="#246084" />
                        <circle cx="-2" cy="-2" r="1" fill="white" />
                    </g>
                ))}
            </g>
        );
    if (
        /liquide|océan|\bmer\b|marée|\beaux?\b|\bondes?\b|vague|niveau de/.test(
            s,
        )
    )
        return (
            <g>
                {[0, 1, 2].map((i) => (
                    <path
                        key={i}
                        transform={`translate(0 ${i * 14})`}
                        d="M-55 -16 q14 -18 28 0 t28 0 t28 0 t28 0 v15 q-14 18 -28 0 t-28 0 t-28 0 t-28 0Z"
                        fill={["#a0f4e4", "#44bacc", "#3480c1"][i]}
                    />
                ))}
            </g>
        );
    if (/levure|cellule|bactérie|microbe/.test(s))
        return (
            <g
                stroke="#ffca80"
                fill="#ad6136"
                strokeWidth="3"
                transform="rotate(32)"
            >
                <ellipse rx="27" ry="36" />
                <ellipse cx="22" cy="-31" rx="14" ry="18" />
                <circle cx="-5" cy="8" r="11" fill="#ffca80" />
                <circle cx="10" cy="-12" r="4" />
            </g>
        );
    if (/réseau|fibre|gluten|maille/.test(s))
        return (
            <g fill="none" stroke="#ffca80" strokeWidth="3">
                {[0, 90].map((a) => (
                    <g key={a} transform={`rotate(${a})`}>
                        {[-32, -16, 0, 16, 32].map((x) => (
                            <path
                                key={x}
                                transform={`translate(${x} 0)`}
                                d="M0 -44 q16 11 0 22 t0 22 t0 22 t0 22"
                            />
                        ))}
                    </g>
                ))}
            </g>
        );
    if (/pâte|mousse|volume/.test(s))
        return (
            <g>
                <path fill="#f3bf80" d="M-53 28 Q-56 -32 0 -32 T53 28Z" />
                {ticks.map((i) => (
                    <circle
                        key={i}
                        fill="#9d6834"
                        cx={((i * 19) % 72) - 36}
                        cy={((i * 13) % 36) - 14}
                        r={2 + (i % 4)}
                    />
                ))}
            </g>
        );
    if (/chaleur|température|thermique/.test(s))
        return (
            <g stroke="#ffa475" strokeWidth="6" fill="none">
                {[-26, 0, 26].map((x) => (
                    <path
                        key={x}
                        transform={`translate(${x} 0)`}
                        d="M0 37 q-18 -18 0 -37 t0 -37"
                    />
                ))}
            </g>
        );
    if (/lumière|couleur|photon|émission/.test(s))
        return (
            <g fill="none" strokeWidth="4">
                {["#f8987e", "#85eac6", "#87b9ff"].map((c, i) => (
                    <path
                        key={c}
                        stroke={c}
                        transform={`translate(0 ${i * 24 - 24})`}
                        d="M-54 0 q9 -16 18 0 t18 0 t18 0 t18 0 t18 0 t18 0"
                    />
                ))}
            </g>
        );
    const icon = picture(label);
    return icon ? (
        <text y="20" fontSize="58" textAnchor="middle">
            {icon}
        </text>
    ) : null;
}

// Named colours in the quoted text only. Swatches illustrate vocabulary,
// never a measured spectrum or an inferred value.
const colours = [
    ["red", "rouge", "#e95250"],
    ["green", "vert", "#3ad48c"],
    ["blue", "bleu", "#5095ff"],
    ["yellow", "jaune", "#ffd76a"],
    ["violet", "violet", "#b487ff"],
    ["pink", "rose", "#ff9cce"],
    ["white", "blanc", "#fff"],
    ["black", "noir", "#18202a"],
];

function Palette({ text, en }: { text: string; en: boolean }) {
    const named = colours.flatMap(([english, french, hex]) => {
        const word = text.match(
            new RegExp(
                "\\b(?:" + english + "|" + french + "(?:e|te)?s?)\\b",
                "i",
            ),
        )?.[0];
        return word ? [{ word, hex, label: en ? english : french }] : [];
    });
    if (named.length < 2) return null;
    return (
        <div className="rr-palette">
            <small>
                {en
                    ? "Colours named in the excerpt · illustrative shades"
                    : "Couleurs nommées dans l’extrait · teintes indicatives"}
            </small>
            {named.map(({ word, hex, label }) => {
                const phrase = text
                    .split(/(?<=[.!?])\s+/)
                    .find((s) => s.includes(word))!;
                const index = phrase.indexOf(word);
                return (
                    <details key={hex}>
                        <summary>
                            <span
                                style={{
                                    backgroundColor: hex,
                                    display: "inline-block",
                                    width: "2em",
                                    height: ".85em",
                                    borderRadius: "1em",
                                    border: "1px solid #8888",
                                }}
                            />{" "}
                            {label}
                        </summary>
                        <p>
                            {phrase.slice(0, index)}
                            <mark>{word}</mark>
                            {phrase.slice(index + word.length)}
                        </p>
                    </details>
                );
            })}
        </div>
    );
}

export function ConceptExplorer({ links, en }: { links: Links; en: boolean }) {
    const group = useId();
    const scenes = links
        .filter((e) => e.evidence?.trim() && (motif(e.from) || motif(e.to)))
        .slice(0, 8);
    if (!scenes.length) return null;
    return (
        <fieldset className="rr-scenes">
            <legend>
                {en ? "Explore the concepts" : "Explorer les phénomènes"}
            </legend>
            <small>
                {en
                    ? "Select an illustration. Symbols are not to scale."
                    : "Choisissez une illustration. Les symboles ne sont pas à l’échelle."}
            </small>
            <div>
                {scenes.map((e, i) => (
                    <label key={i}>
                        <input
                            type="radio"
                            name={group}
                            defaultChecked={i === 0}
                        />
                        {i + 1} · {e.from}
                    </label>
                ))}
            </div>
            {scenes.map((e, i) => (
                <figure key={i}>
                    <div className="rr-pair">
                        {[e.from, e.to].map((name, j) => {
                            const glyph = motif(name);
                            return (
                                <div key={j}>
                                    {glyph && (
                                        <svg
                                            viewBox="-80 -60 160 120"
                                            aria-hidden="true"
                                        >
                                            <circle r="56" fill="#ffffff0b" />
                                            {glyph}
                                        </svg>
                                    )}
                                    <strong>{name}</strong>
                                </div>
                            );
                        })}
                    </div>
                    <figcaption>{e.detail}</figcaption>
                    <Palette text={e.evidence!} en={en} />
                    <details>
                        <summary>
                            {en
                                ? "Check the excerpt"
                                : "Consulter le passage d’origine"}
                        </summary>
                        <blockquote>{e.evidence}</blockquote>
                        <a href={e.url} target="_blank" rel="noreferrer">
                            {en ? "Open source" : "Ouvrir la source"} ↗
                        </a>
                    </details>
                </figure>
            ))}
        </fieldset>
    );
}

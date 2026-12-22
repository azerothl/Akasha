export const readerCss = `
.rr-lab{padding:1.15rem;border:1px solid var(--rr-border);border-radius:16px;margin:2rem 0;break-inside:avoid;overflow-wrap:anywhere}
.rr-lab svg{display:block;width:100%;border-radius:12px;background:#10263b;print-color-adjust:exact}
.rr-lab output{display:block;text-align:center;padding:.7rem;font-size:1.12rem;font-weight:650;font-variant-numeric:tabular-nums}
.rr-lab label{display:block;margin:.5rem 0}
.rr-knob label{display:flex;align-items:center;justify-content:space-between;gap:.45rem;flex-wrap:wrap}
.rr-knob input[type=number]{width:7em;background:transparent;color:inherit;font:inherit;border:1px solid var(--rr-border);border-radius:8px;padding:.2em .4em}
.rr-knob input:invalid{outline:2px solid #c75636}
.rr-lab input[type=range]{display:block;width:100%;cursor:pointer;accent-color:#159b88;min-height:28px}
.rr-lab button{background:transparent;color:inherit;padding:.45rem .8rem;border-radius:20px;border:1px solid var(--rr-border);cursor:pointer}
.rr-lab select{max-width:100%;padding:.4rem;border:1px solid var(--rr-border);border-radius:8px;font:inherit}
.rr-whatif>div{border-top:1px solid var(--rr-border);padding:.5rem 0}
.rr-whatif input{width:auto;accent-color:#158576}
@media screen{.rr-whatif>div:has(input:not(:checked))>div{display:none}}
.rr-transport{display:flex;align-items:center;gap:.45rem;flex-wrap:wrap;margin:.6rem 0}.rr-transport span{font-variant-numeric:tabular-nums;margin-left:auto}.rr-motion output{font-size:1rem}.rr-motion input[type=range]{margin:.2rem 0}.rr-lab summary{cursor:pointer}
@media print{.rr-lab button,.rr-lab input[type=range]{display:none}}

.rr-difference label{cursor:pointer}
.rr-difference input{width:auto;accent-color:#168677}
@media screen{.rr-difference:not(:has(input:checked)) .rr-delta{display:none}}
@media print{.rr-difference label{display:none}}
.rr-scenes{min-inline-size:0;margin:2rem 0;padding:1rem;border:1px solid var(--rr-border);border-radius:16px;overflow-wrap:anywhere}
.rr-scenes legend{font-weight:700;padding:0 .45rem}
.rr-scenes>div{display:flex;flex-wrap:wrap;gap:.45rem;margin:.9rem 0}
.rr-scenes label{display:flex;align-items:center;gap:.35rem;cursor:pointer;font-size:.86rem;border:1px solid var(--rr-border);padding:.35rem .65rem;border-radius:20px}
.rr-scenes input{width:auto;margin:0;accent-color:#168677}
.rr-scenes label:has(:checked){background:#13675f;color:white}
.rr-scenes figure{margin:0;break-inside:avoid}
.rr-scenes .rr-pair{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));border-radius:12px;background:linear-gradient(115deg,#112842,#15444f);color:#fff;text-align:center;padding:1rem .4rem}
.rr-scenes .rr-pair>div{display:flex;flex-direction:column;align-items:center;justify-content:center;padding:.3rem}
.rr-scenes .rr-pair>div+div{border-left:1px solid #ffffff36}
.rr-scenes .rr-pair strong{color:white;font-size:.94rem}
.rr-scenes svg{width:100%;max-width:185px}
.rr-scenes figcaption{font-size:1rem;margin:.8rem 0;color:inherit}
.rr-scenes summary{cursor:pointer;font-size:.9rem}
@media screen{
.rr-scenes:has(>div label:nth-child(1) input:checked)>figure:not(:nth-of-type(1)){display:none}
.rr-scenes:has(>div label:nth-child(2) input:checked)>figure:not(:nth-of-type(2)){display:none}
.rr-scenes:has(>div label:nth-child(3) input:checked)>figure:not(:nth-of-type(3)){display:none}
.rr-scenes:has(>div label:nth-child(4) input:checked)>figure:not(:nth-of-type(4)){display:none}
.rr-scenes:has(>div label:nth-child(5) input:checked)>figure:not(:nth-of-type(5)){display:none}
.rr-scenes:has(>div label:nth-child(6) input:checked)>figure:not(:nth-of-type(6)){display:none}
.rr-scenes:has(>div label:nth-child(7) input:checked)>figure:not(:nth-of-type(7)){display:none}
.rr-scenes:has(>div label:nth-child(8) input:checked)>figure:not(:nth-of-type(8)){display:none}
}
@media print{.rr-scenes>div,.rr-scenes>small{display:none}.rr-scenes .rr-pair{print-color-adjust:exact}}
/* Shared between the workspace, print and the offline HTML reader. */
.research-report-page:has(.rr-reader) {max-width:70rem}
.research-report-page .research-report-cover {background:none;box-shadow:none;border:0;border-bottom:1px solid var(--rr-border);border-radius:0;padding:1rem 0 1.6rem;margin:0 auto 2rem}
.research-report-page .research-report-cover h1 {font:700 clamp(1.9rem,4vw,3.2rem)/1.13 Georgia,serif;letter-spacing:-.03em;max-width:32ch;margin:0 0 .8rem}
.research-report-page .research-report-stats-grid {display:flex;flex-wrap:wrap;gap:.8rem;margin:.75rem 0 0}
.research-report-page .research-report-stats-grid span {background:none;color:var(--rr-muted);padding:0;border:0;font:inherit;font-size:.85rem}
.research-report-page .research-report-body {background:none;padding:0;box-shadow:none;border:none}
.rr-reader {container-type:inline-size;min-width:0;overflow-wrap:anywhere;--line:var(--rr-border,rgba(140,153,175,.35));--accent:var(--rr-accent,#9585ec)}
.rr-progress {height:3px;position:sticky;top:0;z-index:5;pointer-events:none;background:var(--line)}
.rr-progress:after {content:"";display:block;width:100%;height:100%;background:var(--accent);transform-origin:left;transform:scaleX(var(--read,0))}
.rr-layout {display:grid;grid-template-columns:minmax(0,1fr);gap:1.75rem;padding-top:1.4rem}
.rr-index {align-self:start;display:block;font:14px/1.45 system-ui,sans-serif;min-width:0}
.rr-index strong {display:block;text-transform:uppercase;letter-spacing:.13em;font-size:11px;margin-bottom:.75rem}
.rr-index div {display:flex;overflow-x:auto;gap:.3rem}
.rr-reader .rr-index a {display:block;flex:none;color:inherit;text-decoration:none;padding:.55rem .75rem;border-left:2px solid var(--line);opacity:.83;white-space:nowrap}
.rr-reader .rr-index a:is(:hover,[aria-current]) {opacity:1;border-color:var(--accent);background:color-mix(in srgb,var(--accent) 12%,transparent)}
.rr-story {min-width:0;max-width:48rem;margin:auto;width:100%}
.rr-part {scroll-margin-top:1.25rem}
.rr-reader .rr-part h2 {font:700 clamp(1.45rem,3vw,2rem)/1.24 Georgia,serif;letter-spacing:-.018em;padding:0;border:0;margin:2.1rem 0 1rem}
.rr-reader .rr-part:first-child h2 {margin-top:0}
.rr-reader .rr-part p {font:400 1.055rem/1.78 system-ui,sans-serif;margin:0 0 1.1em}
.rr-reader .rr-part a {text-underline-offset:.2em}
.rr-reader .rr-part table {display:block;overflow-x:auto;max-width:100%}
.rr-reader .rr-explore {border:1px solid var(--line);background:transparent;color:inherit;border-radius:20px;padding:6px 12px;font-size:.8rem;cursor:pointer}
.rr-reader .rr-explore:hover {border-color:var(--accent)}
.rr-reader .rr-topic {margin:1.7rem 0 2rem;background:#f1f6fa;color:#16304b;border-radius:16px;border:1px solid #cfdee8;padding:clamp(12px,3cqw,26px);font:15px/1.5 system-ui,sans-serif;overflow:hidden}
.rr-reader .rr-topic figcaption {color:#143148;font:700 1.25rem/1.3 system-ui,sans-serif;margin:0 0 .8rem;text-align:left}
.rr-reader .rr-topic p {font:400 .94rem/1.56 system-ui,sans-serif;color:#26435a;margin:.6rem 0 0}
.rr-reader .rr-topic code {background:#dce7ef;color:#143148}
.rr-reader .rr-topic a {color:#006959;font-weight:650}
.rr-canvas {overflow-x:auto}
.rr-canvas svg {display:block;width:100%;min-width:590px;max-width:none}
.rr-compare>div>strong {display:flex;align-items:center;gap:12px;padding:10px 0;color:#16304b;font-size:1rem}
.rr-compare>div>strong svg {color:#0a7469;flex:none}
.rr-compare>div>div {display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}
.rr-compare>div>div>div,.rr-concepts>div {padding:15px;border-radius:9px;background:white;border-top:3px solid #087568;break-inside:avoid}
.rr-compare>div>div>div+div {border-top-color:#5545aa}
.rr-compare>div>div>div+div a {color:#5545aa}
.rr-concepts>div {display:flex;align-items:start;gap:16px;margin-top:8px}
.rr-concepts svg {flex:none;color:#087568}
.rr-reader .rr-extra,.research-report-page .rr-appendix {border-top:1px solid var(--line,var(--rr-border));padding:.85rem 0;margin-top:1rem}
.rr-extra summary,.rr-appendix summary {cursor:pointer;font:600 .94rem/1.45 system-ui,sans-serif}
.rr-flow {display:grid;grid-template-columns:repeat(2,minmax(0,1fr));column-gap:18px;text-align:center}
.rr-glossary{margin:2rem 0;padding:1.2rem;border-left:3px solid var(--accent);background:color-mix(in srgb,var(--accent) 6%,transparent)}
.rr-glossary summary{cursor:pointer;margin-top:.7rem;font-weight:600}
.rr-glossary summary::first-letter{text-transform:uppercase}
.rr-flow>div {display:grid;grid-template-rows:subgrid;grid-row:span 4;row-gap:0;--tone:#006959;color:var(--tone)}
.rr-flow>div+div {--tone:#50429d}
.rr-flow>div>strong {display:block;border-radius:10px 10px 0 0;background:var(--tone);color:white;padding:13px;font-size:1.15rem}
.rr-flow svg {display:block;margin:auto}
.rr-flow>div>div {display:flex;flex-direction:column}
.rr-reader .rr-analysis a {color:var(--accent);text-decoration:underline}
.rr-measurements {margin:14px 0}
.rr-analysis {border-left:3px solid #148477;padding-left:14px;margin-top:12px}
.rr-pair {margin-top:12px;padding:12px;background:white;border-radius:12px}
.rr-pair-nodes {display:grid;grid-template-columns:1fr minmax(40px,14%) 1fr;align-items:center;text-align:center;overflow-wrap:anywhere}
.rr-pair-nodes strong {background:#173854;color:#fff;padding:9px;border-radius:8px;font-size:14px}
.rr-pair-nodes strong:last-child {color:#143148;background:#d0f0e2}
.rr-reader .rr-mechanism details summary {font-size:13px;color:#186256;cursor:pointer}
.rr-mechanism-layout {display:grid;grid-template-columns:minmax(0,1.12fr) minmax(0,1fr);gap:20px;align-items:center}
.rr-mechanism-canvas {overflow:auto;text-align:center;min-width:0}
.rr-mechanism-canvas svg {max-width:none;display:inline-block;height:auto}
.rr-reader .rr-mechanism ol {padding-left:22px;margin:0;color:#16304b}
.rr-reader .rr-mechanism li {margin:0 0 16px}
.rr-reader .rr-mechanism li::marker {color:#963e11;font-weight:bold}
.rr-reader .rr-mechanism p {margin:3px 0;font-size:14px}
.rr-reader .rr-mechanism a {font-size:12px}
@container(max-width:680px){.rr-mechanism-layout{grid-template-columns:minmax(0,1fr)}}
.rr-network {display:grid;grid-template-columns:26% 25% 49%;margin-top:12px;position:relative}
.rr-network>div {display:grid;grid-auto-rows:1fr;align-items:center;min-width:0}
.rr-network>svg {width:25%;height:100%;position:absolute;left:26%;top:0}
.rr-network>div:last-child {grid-column:3}
.rr-network strong,.rr-reader .rr-network a {padding:8px 10px;border-radius:10px;overflow-wrap:anywhere;line-height:1.28;margin:4px 0}
.rr-network strong {text-align:center;color:#fff}
.rr-reader .rr-network a {background:white;border:1px solid #c8d7e5;font-size:14px;color:#143148}
.rr-network small {display:block;color:#16635d;margin-top:3px}
@container(max-width:500px){.rr-network strong,.rr-reader .rr-network a{padding:5px;font-size:12px}}
.rr-branches {border-left:2px solid #639897;padding-left:18px;margin-left:4px}
.rr-branch,.rr-relation {display:grid;align-items:center;gap:12px;padding:12px;background:white;border-radius:12px;margin:10px 0;overflow-wrap:anywhere;position:relative}
.rr-branch {grid-template-columns:1fr 2fr}
.rr-branch:before {content:"";position:absolute;left:-18px;width:18px;top:50%;border-top:2px solid #639897}
.rr-branch>a span {display:block;font-size:1.55rem}
.rr-relation {grid-template-columns:1fr 1fr 1.4fr}
.rr-pictogram {display:block;font:32px/1.35 "Segoe UI Emoji",sans-serif}
.rr-relation strong,.rr-relation div {padding:12px;border-radius:10px;background:#dcf4ec}
.rr-relation div {background:#e8effb}
.rr-relation>span {color:#934617;text-align:center;font-weight:600}
.rr-relation svg {display:block;margin:6px auto}
.rr-relation a,.rr-branch p a {font-size:12px;display:block}
@container (max-width:560px){.rr-branch,.rr-relation {grid-template-columns:1fr}.rr-relation svg{transform:rotate(90deg);width:30px;height:30px}}
.rr-node {flex:1;background:white;padding:12px;border:1px solid #d5e0e9;border-radius:0 0 10px 10px}
.rr-node strong {color:#143148;display:block;margin:6px auto}
.rr-reader .rr-node a {display:inline-block;color:var(--tone);padding:3px 8px;margin:2px;background:#edf3fa;border-radius:6px;font-size:14px}
.rr-node a:hover {text-decoration:underline}
.rr-reader .rr-index .rr-narrow {display:none}
@container (min-width: 860px) {
  .rr-layout {grid-template-columns:minmax(12rem,22%) minmax(0,1fr);gap:3rem}
  .rr-index {position:sticky;top:1.5rem;max-height:85vh;overflow-y:auto}
  .rr-index div {display:block}
  .rr-reader .rr-index a {white-space:normal}
}
@container (max-width: 550px) {
  .rr-compare>div>div {grid-template-columns:1fr}
  .rr-flow {gap:6px}
  .rr-node {padding:8px 3px}
  .rr-reader .rr-node a {padding:4px;font-size:13px}
  .rr-reader .rr-index div {display:none}
  .rr-reader .rr-index .rr-narrow {display:block}
  .rr-reader .rr-index .rr-narrow a {white-space:normal}
  .rr-reader .rr-index>strong {display:none}
  .rr-narrow summary {font-weight:600;cursor:pointer;padding:9px 0}
  .rr-layout {gap:.6rem}
  .rr-reader .rr-part p {font-size:1rem}
}
@media(max-width:600px){body:has(.research-report-page){padding:1rem}}
@media print {
  .rr-reader {container-type:normal}
  .rr-index,.rr-progress,.rr-explore {display:none!important}
  .rr-layout {display:block}
  .rr-reader .rr-topic {overflow:visible;print-color-adjust:exact}
  .rr-canvas svg {min-width:0}
  .rr-canvas,.rr-compare>div,.rr-concepts>div {break-inside:avoid}
}

.rr-mast,.rr-biblio{max-width:49rem;margin:1.75rem auto;overflow-wrap:anywhere}
.rr-mast h1,.research-report-page .research-report-cover h1{font:700 clamp(1.95rem,5vw,3.55rem)/1.08 Georgia,serif;letter-spacing:-.034em;text-wrap:balance;margin:.6em 0}
.rr-mast>small{font:600 .76rem system-ui;letter-spacing:.14em;color:var(--accent)}
.rr-plates,.rr-photo{margin:2em auto;break-inside:avoid}
.rr-plates>div,.rr-art,.rr-photo img{width:100%;border-radius:16px;overflow:hidden}
.rr-plates>div{background:#101e30;color:#d4fcfa;text-align:center;padding-bottom:.65em}
.rr-plates canvas{display:block;width:100%;margin-bottom:.4rem}
.rr-photo img{display:block;max-height:27rem;object-fit:contain;background:#10263b}
.rr-reader figcaption{font:italic .92rem/1.5 Georgia,serif;margin-top:.7em}
.rr-biblio{border-top:1px solid var(--rr-border,#8a9ba8);padding-top:1em}
.rr-biblio li{margin:.75rem 0;line-height:1.5}
.rr-fields select{max-width:100%}
.rr-reader .rr-layout{display:block;max-width:46rem;margin:auto}
.rr-reader .rr-index{position:static;max-height:none;margin-bottom:1.6rem}
.rr-reader .rr-index strong,.rr-reader .rr-index div{display:none}
.rr-reader .rr-index .rr-narrow{display:block}
.rr-reader .rr-index a{white-space:normal}
.rr-reader .rr-part:first-child>div>p:first-of-type{font:1.24rem/1.65 Georgia,serif}
.rr-reader .rr-part>div>p{max-width:70ch;text-wrap:pretty}
.rr-reader .rr-progress{top:0;pointer-events:none}
`;

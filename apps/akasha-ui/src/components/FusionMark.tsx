export function FusionMark({ size = 24 }: { size?: number }) {
  return (
    <svg className="fusion-mark" width={size} height={size} viewBox="0 0 36 36" aria-hidden="true">
      <path fill="currentColor" d="M16.5 2a1.6 1.6 0 0 1 3 0C23.8 13.5 22 12.2 34 16.5a1.6 1.6 0 0 1 0 3C22 23.8 23.8 22 19.5 34a1.6 1.6 0 0 1-3 0C12.2 22 14 23.8 2 19.5a1.6 1.6 0 0 1 0-3C14 12.2 12.2 14 16.5 2Z" />
      <path fill="var(--fusion-soft)" d="m18 8 3.2 6.8L28 18l-6.8 3.2L18 28l-3.2-6.8L8 18l6.8-3.2z" />
    </svg>
  );
}

const paths = {
  edit: "M4 15 16 3l5 5L9 20H4v-5Zm10-9 4 4",
  undo: "M3 9h12a6 6 0 0 1 0 12h-2M9 3 3 9l6 6",
  save: "M6 4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v17l-6-4-6 4Z",
  close: "M6 6l12 12M6 18 18 6",
  arrow: "M12 20V4m-7 7 7-7 7 7",
  pin: "m15 3 6 6m-7-5-5 5-4 1 9 9 1-4 5-5M9 15l-6 6",
  moon: "M21 13A9 9 0 0 1 11 3a9 9 0 1 0 10 10Z",
  sun: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0M12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4",
  new: "M13 4H6a3 3 0 0 0-3 3v11a3 3 0 0 0 3 3h11a3 3 0 0 0 3-3v-6m-4-7 3 3m-9 3 8-8a2.1 2.1 0 0 1 3 3l-8 8-4 1Z",
  search: "M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0ZM16 16l5 5",
  history: "M3 4v6h6M3 10a9 9 0 1 1 1 7m8-10v5l3 2",
  folder: "M3 7V5a1 1 0 0 1 1-1h5l2 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z",
  chat: "M20 14a4 4 0 0 1-4 4H9l-5 3V7a4 4 0 0 1 4-4h8a4 4 0 0 1 4 4Z",
  mission: "m12 3 10 5-10 5L2 8Zm-10 9 10 5 10-5M2 16l10 5 10-5",
  document: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z M14 2v6h6M8 13h6M8 17h4",
  split: "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM14 4v16",
  expand: "M3 9V3h6m6 0h6v6m0 6v6h-6m-6 0H3v-6",
  shrink: "M9 3v6H3m12-6v6h6M9 21v-6H3m12 6v-6h6",
  model: "M3 6h4m4 0h10M3 12h10m4 0h4M3 18h4m4 0h10M8 4v4m8 2v4m-8 2v4",
  download: "M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4",
};

export function FusionIcon({ name }: { name: keyof typeof paths }) {
  return <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={paths[name]} />
  </svg>;
}

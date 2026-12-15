// Simple 24-unit outlines shared by both layouts.
const paths = {
    back: 'M20 12H4m7-7-7 7 7 7', right:'m9 6 6 6-6 6', up:'m6 15 6-6 6 6', down:'m6 9 6 6 6-6',
    x:'M6 6l12 12M6 18 18 6', plus:'M12 5v14M5 12h14', check:'m4 12 5 5L20 6',
    search:'M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0ZM16 16l5 5',
    done:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM7.5 12l3 3 6-6',
    edit:'m4 15 12-12q1-1 2 0l3 3q1 1 0 2L9 20l-6 1Zm10-10 5 5',
    download:'M12 3v12m-5-5 5 5 5-5M4 16v3q0 2 2 2h12q2 0 2-2v-3',
    upload:'M12 16V3M7 8l5-5 5 5M4 16v3q0 2 2 2h12q2 0 2-2v-3',
    save:'M6 3H4Q3 3 3 5v14q0 2 2 2h14q2 0 2-2V8l-5-5H6Zm1 0v6h9V3m-9 18v-8h10v8',
    sun:'M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4',
    moon:'M20.9 14.8A9.3 9.3 0 1 1 9.2 3.1a9 9 0 0 0 11.7 11.7Z',
    grid:'M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z',
    monitor:'M4 4h16q2 0 2 2v10q0 1-2 1H4q-2 0-2-1V6q0-2 2-2ZM12 17v4m-5 0h10',
    phone:'M8 2h8q3 0 3 3v14q0 3-3 3H8q-3 0-3-3V5q0-3 3-3zm3 17h2',
    watch:'M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0Zm-8-4v4l3 2M8 5l1-4h6l1 4M8 19l1 4h6l1-4',
    clock:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0Zm-10-6v6l4 2',
    eye:'M2 12s3.7-7 10-7 10 7 10 7-3.7 7-10 7-10-7-10-7Zm13 0a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z',
    trash:'M3 6h18M9 6V3h6v3m-10 0 1 13q0 2 2 2h8q2 0 2-2l1-13m-9 4v7m4-7v7',
    doc:'M6 2h8l5 5v13q0 2-2 2H6q-2 0-2-2V4q0-2 2-2ZM14 2v6h5M8 12h7m-7 4h5',
    md:'M2 18V6h20v12ZM5 15V9l3 3 3-3v6m6-6v6m-2-2 2 2 2-2',
    bluetooth:'M6 6l11.5 11.5L12 22V2l5.5 4.5L6 18', bluetoothOff:'M3 3l18 18M12 7V2l5.5 4.5-3 3m-4 4L6 18m6-6v10l5.5-4.5',
    lock:'M6 10h12q2 0 2 2v7q0 2-2 2H6q-2 0-2-2v-7q0-2 2-2Zm1 0V7a5 5 0 0 1 10 0v3m-5 4v3',
    alert:'M12 9v4m0 3v.2M10.3 4a2 2 0 0 1 3.4 0L22 18a2 2 0 0 1-1.7 3H3.7A2 2 0 0 1 2 18Z',
    info:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM12 11v5m0-9v.3',
    reset:'M4 10a8.4 8.4 0 1 1 1.2 7M4 4v6h6',
    undo:'M9 5 3 11l6 6m-6-6h10q7 0 7 7v1',redo:'M15 5l6 6-6 6m6-6H11q-7 0-7 7v1',
    link:'m10 14 4-4M7 12l-2 2a4 4 0 0 0 6 6l3-3q2-2 0-5m3 0 2-2a4 4 0 0 0-6-6l-3 3q-2 2 0 5',
    list:'M8 6h13M8 12h13M8 18h13M3 6h.5M3 12h.5M3 18h.5',
    task:'M4 4h16v16H4Zm4 8 3 3 5-6',copy:'M8 8h13v13H8ZM4 16H3V3h13v1',
    logout:'M10 4H4v16h6m-1-8h12m-5-5 5 5-5 5',
    book:'M12 6Q8 3 2 4v15q6-1 10 2 4-3 10-2V4q-6-1-10 2v15',
    wifi:'M2 8q10-8 20 0M6 12q6-5 12 0m-9 4q3-3 6 0m-3 3v.1'
}
function icon(name, size = 22) {
    const inner = name === 'more'
        ? [5,12,19].map(y => `<circle cx="12" cy="${y}" r="1.8" fill="currentColor" stroke="none"/>`).join('')
        : `<path d="${paths[name] || paths.doc}"/>`
    return `<svg width="${size}" height="${size}" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">${inner}</svg>`
}
function brand() {
    return `<span class="brand"><svg aria-hidden="true" viewBox="0 0 44 44" width="40" height="40">
    <rect width="44" height="44" rx="14" fill="#222424"/>
    <path d="M8 12q8-1 13 3v19q-5-4-13-3zM36 12q-8-1-13 3v19q5-4 13-3z" fill="#d8fb76"/>
    <path d="M25 14Q28 9 33 8v17q-5 1-8 5Z" fill="#bcb0ff"/></svg>Reader</span>`
}
function fileIcon(md) {
    return `<span class="type-icon ${md?'md':'txt'}"><svg aria-hidden="true" viewBox="0 0 26 30" width="24" height="28">
    <path d="M2 4q0-3 3-3h10l9 9v16q0 3-3 3H5q-3 0-3-3z" fill="currentColor"/>
    <path d="M15 1v6q0 3 3 3h6" fill="white" opacity=".58"/>
    <path d="${md?'M6 22v-7l3 4 3-4v7M18 15v7m-2-2 2 2 2-2':'M7 15h12M7 19h12M7 23h7'}" stroke-width="1.7" fill="none" stroke="white" stroke-linecap="round" stroke-linejoin="round"/></svg></span>`
}

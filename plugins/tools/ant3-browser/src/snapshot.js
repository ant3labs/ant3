({ prefix, selector, offset, incomplete }) => {
    const text = e => ((incomplete ? e.textContent : e.innerText || e.textContent) || "").trim();
    const label = e => (e.getAttribute("aria-label") || e.getAttribute("placeholder") || text(e)).slice(0, 160);
    const refs = new Map();
    const elements = Array.from(document.querySelectorAll(
        'a[href],button,input,select,textarea,[role="button"],[contenteditable="true"],[tabindex]'
    )).filter(e => e.type !== "hidden").slice(0, 100).map((e, i) => {
        const ref = prefix + "-" + i;
        refs.set(ref, { e, label: label(e), href: e.href });
        return { ref, tag: e.tagName, id: e.id, label: label(e), type: e.type, disabled: !!e.disabled,
            value: e.type === "password" ? undefined : String(e.value || "").slice(0, 150),
            href: e.href ? e.href.slice(0, 512) : undefined };
    });
    globalThis.__ant3Refs = { refs, label };
    if (selector) {
        const rows = Array.from(document.querySelectorAll(selector));
        return JSON.stringify({ total: rows.length, rows: rows.slice(offset, offset+40).map(e =>
            ({ text: text(e).slice(0, 1000), href: e.href?.slice(0, 512) })) });
    }
    const root = (document.body || document.documentElement).cloneNode(true);
    for (const e of root.querySelectorAll("script,style,noscript,template,[hidden]")) e.remove();
    const body = text(root);
    return JSON.stringify({ title: document.title.slice(0, 512), elements, text: body.slice(offset,offset+12000),
        next_offset: body.length > offset+12000 ? offset+12000 : null });
}

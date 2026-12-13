({ action, selector, ref, value, delta }) => {
    let e = window;
    if (ref) {
        const state = globalThis.__ant3Refs;
        const old = state?.refs.get(ref);
        if (!old || !document.contains(old.e) || old.label !== state.label(old.e) || old.href !== old.e.href)
            return "stale";
        e = old.e;
    } else if (selector) {
        const matches = document.querySelectorAll(selector);
        if (matches.length !== 1) return "target";
        e = matches[0];
    }
    if (e.disabled) return "target";
    globalThis.__ant3Refs = null;
    switch (action) {
        case "click": e.click(); break;
        case "fill":
            if (!["INPUT", "TEXTAREA"].includes(e.tagName) || e.readOnly || e.type === "file") return "target";
            globalThis.__obscura_setFieldValue(e, "value", value);
            e.dispatchEvent(new Event("input", { bubbles:true }));
            e.dispatchEvent(new Event("change", { bubbles:true }));
            break;
        case "select":
            const option = Array.from(e.options || []).find(o => o.value === value || o.textContent === value);
            if (!option || option.disabled) return "target";
            e.value = option.value;
            e.dispatchEvent(new Event("change", { bubbles:true }));
            break;
        case "press":
            e.focus();
            for (const t of ["keydown","keyup"]) e.dispatchEvent(new KeyboardEvent(t,{key:value,bubbles:true}));
            break;
        case "scroll": e.scrollBy(0,delta); break;
    }
    return "ok";
}

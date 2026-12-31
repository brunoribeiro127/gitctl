// Adds a version picker to the menu bar of the published site.
//
// Each version is a book in its own folder, next to a versions.json that lists
// them. A book built on its own has no such file, and gets no picker.
(async () => {
    // Set by mdBook: the way from this page to the top of its book.
    const book = new URL(path_to_root || ".", document.baseURI);
    const site = new URL("..", book);
    const current = book.pathname.split("/").at(-2);

    let versions;
    try {
        const response = await fetch(new URL("versions.json", site));
        if (!response.ok) return;
        versions = await response.json();
    } catch {
        return;
    }
    if (!versions.includes(current)) return;

    const picker = document.createElement("select");
    picker.title = "Version of the documentation";
    picker.setAttribute("aria-label", picker.title);
    for (const version of versions) {
        picker.add(new Option(version, version, false, version === current));
    }

    picker.addEventListener("change", async () => {
        const top = new URL(`${picker.value}/`, site);
        // Stay on the same page if that version has it.
        const page = new URL(location.pathname.slice(book.pathname.length), top);
        const found = await fetch(page, { method: "HEAD" }).then((r) => r.ok, () => false);
        location.href = found ? page : top;
    });
    // A select cannot have an arrow of its own, so what is around it does.
    const button = document.createElement("span");
    button.className = "version-picker";
    button.append(picker);
    document.querySelector(".right-buttons")?.prepend(button);
})();

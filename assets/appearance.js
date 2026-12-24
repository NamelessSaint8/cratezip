(() => {
    const key = "cratezip.appearance";
    const systemLight = window.matchMedia("(prefers-color-scheme: light)");
    const root = document.documentElement;
    let preference = "system";
    try {
        const saved = localStorage.getItem(key);
        if (saved === "light" || saved === "dark") preference = saved;
    } catch {
        // Appearance still works when this webview cannot access storage.
    }

    function applyAppearance() {
        const useLight = preference === "light" || (preference === "system" && systemLight.matches);
        root.dataset.appearance = useLight ? "light" : "dark";
    }

    applyAppearance();
    systemLight.addEventListener("change", applyAppearance);

    const observer = new MutationObserver(() => {
        const picker = document.getElementById("appearance");
        if (!picker) return;
        observer.disconnect();
        picker.value = preference;
        picker.addEventListener("change", () => {
            preference = picker.value;
            applyAppearance();
            try {
                localStorage.setItem(key, preference);
            } catch {
                // Keep the selected appearance for the current window.
            }
        });
    });
    // The desktop webview mounts the sidebar after loading the document head.
    observer.observe(root, { childList: true, subtree: true });
})();

() =>
  import("preact").then(({ h, render }) => ({
    mount: (component, props, island) => {
      island.replaceChildren();
      try {
        render(h(component, props), island);
      } catch (error) {
        // Forget the half-rendered tree, so a retry starts from nothing.
        try {
          render(null, island);
        } catch {}
        throw error;
      }
    },
    unmount: (island) => render(null, island),
  }))

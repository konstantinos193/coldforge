() =>
  Promise.all([import("react"), import("react-dom/client")]).then(
    ([react, dom]) => {
      // Both are CommonJS: their exports are under `default`.
      const { Component, createElement } = react.default ?? react;
      const { createRoot } = dom.default ?? dom;
      const roots = new WeakMap();
      const drop = (island) => {
        roots.get(island)?.unmount();
        roots.delete(island);
      };
      // React renders after `render()` returns. This says whether the first render worked, and
      // renders nothing when it threw. An error after that is React's to report, as without it.
      class First extends Component {
        constructor(props) {
          super(props);
          this.state = { failed: null };
        }
        static getDerivedStateFromError(error) {
          return { failed: { error } };
        }
        componentDidMount() {
          // A layout effect that threw is caught before this runs.
          queueMicrotask(() => {
            if (this.state.failed) return;
            this.mounted = true;
            this.props.done();
          });
        }
        componentDidCatch(error) {
          if (!this.mounted) this.props.fail(error);
        }
        render() {
          const { failed } = this.state;
          if (failed && this.mounted) throw failed.error;
          return failed ? null : this.props.children;
        }
      }
      return {
        // The fallback shows until React commits the first render, which replaces it.
        mount: async (component, props, island) => {
          const root = createRoot(island);
          roots.set(island, root);
          try {
            await new Promise((done, fail) =>
              root.render(createElement(First, { done, fail }, createElement(component, props))),
            );
          } catch (error) {
            drop(island);
            throw error;
          }
        },
        unmount: drop,
      };
    },
  )

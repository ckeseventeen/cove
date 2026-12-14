import { Component, type ErrorInfo, type ReactNode } from "react";

type Props = { children: ReactNode };
type State = { error: Error | null };

/** Top-level React error boundary so unexpected render crashes show a recoverable fallback. */
export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Cove UI error boundary caught error:", error, info);
  }

  render() {
    if (this.state.error) {
      return (
        <main className="empty-state" role="alert">
          <h2>界面遇到了一个问题</h2>
          <p className="secondary">{this.state.error.message || "未知渲染错误"}</p>
          <button type="button" className="btn prominent" onClick={() => window.location.reload()}>
            重新加载
          </button>
        </main>
      );
    }
    return this.props.children;
  }
}

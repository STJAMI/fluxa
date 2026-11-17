import { Component, ErrorInfo, type ReactNode } from 'react';
import { AlertTriangle, RotateCcw } from 'lucide-react';
import { coreClient } from '../../lib/coreClient';

interface Props {
  children: ReactNode;
}

interface State {
  hasError: boolean;
  error: Error | null;
}

export class DownloadListErrorBoundary extends Component<Props, State> {
  public state: State = {
    hasError: false,
    error: null,
  };

  public static getDerivedStateFromError(error: Error): State {
    return { hasError: true, error };
  }

  public componentDidCatch(error: Error, errorInfo: ErrorInfo): void {
    const message = error?.message || String(error);
    const stack = error?.stack || errorInfo?.componentStack || undefined;

    // Dispatch log_client_error to CoreManager so it writes to fluxa.log
    coreClient
      .dispatch('log_client_error', { message, stack })
      .catch((err) => {
        console.error('Failed to log client error to core:', err);
      });
  }

  private handleRetry = () => {
    this.setState({ hasError: false, error: null });
  };

  public render(): ReactNode {
    if (this.state.hasError) {
      return (
        <div
          data-testid="download-list-error-boundary"
          className="flex-1 flex flex-col items-center justify-center p-8 select-none"
        >
          <div className="glass-card max-w-sm w-full p-8 flex flex-col items-center text-center shadow-glass border border-status-error/30">
            <div className="w-16 h-16 rounded-full bg-status-error/10 flex items-center justify-center mb-4 text-status-error">
              <AlertTriangle className="w-8 h-8" />
            </div>
            <h3 className="text-base font-semibold text-content-primary">
              Something went wrong in this view
            </h3>
            <p className="text-xs text-content-muted mt-1.5 mb-6 line-clamp-3">
              {this.state.error?.message || 'An unexpected rendering error occurred.'}
            </p>
            <button
              onClick={this.handleRetry}
              className="gradient-btn h-9 px-5 text-xs font-semibold rounded-control flex items-center gap-2"
            >
              <RotateCcw className="w-4 h-4 stroke-[2.5]" />
              <span>Retry</span>
            </button>
          </div>
        </div>
      );
    }

    return this.props.children;
  }
}

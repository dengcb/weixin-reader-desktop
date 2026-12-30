import { afterEach, beforeEach, describe, expect, it, mock } from 'bun:test';
import { AppRuntime } from '../app_runtime';
import { getPluginLoader } from '../plugin_loader';
import { createSiteContext } from '../site_context';

const FILTER_ID = 'wxrd-dark-mode-filter';
const loader = getPluginLoader();
const context = createSiteContext();
const originalGetActive = loader.getActivePlugin;
const originalMatchMedia = window.matchMedia;

describe('ThemeManager follows SPA routes', () => {
  let isReader = false;
  let runtime: AppRuntime;

  beforeEach(() => {
    loader.getActivePlugin = mock(() => ({ manifest: { capabilities: {} } }) as any);
    Object.defineProperty(context, 'isReaderPage', { configurable: true, get: () => isReader });
    window.matchMedia = (() => ({
      matches: true,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    })) as unknown as typeof window.matchMedia;
    runtime = new AppRuntime();
  });

  afterEach(() => {
    for (const disposable of (runtime as any).disposables) disposable.destroy();
    (runtime as any).disposables.length = 0;
    delete (context as any).isReaderPage;
    loader.getActivePlugin = originalGetActive;
    window.matchMedia = originalMatchMedia;
  });

  const navigate = (reader: boolean): void => {
    isReader = reader;
    window.dispatchEvent(new CustomEvent('ipc:route-changed', {
      detail: { isReader: reader, url: location.href, pathname: location.pathname },
    }));
  };

  it('removes the inversion filter when entering a reader page and restores it on leaving', () => {
    isReader = false;
    (runtime as any).createManagers(isReader);
    expect(document.getElementById(FILTER_ID)).not.toBeNull();
    navigate(true);
    expect(document.getElementById(FILTER_ID)).toBeNull();
    expect(document.documentElement.classList.contains('wxrd-theme-inverted')).toBe(false);
    navigate(false);
    expect(document.getElementById(FILTER_ID)).not.toBeNull();
  });

  it('applies the filter after leaving when the session started on a reader page', () => {
    isReader = true;
    (runtime as any).createManagers(isReader);
    expect(document.getElementById(FILTER_ID)).toBeNull();
    navigate(false);
    expect(document.getElementById(FILTER_ID)).not.toBeNull();
  });
});

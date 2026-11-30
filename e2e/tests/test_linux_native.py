"""Exercise the compiled Linux app via WebKitGTK, without a reading account.

Run inside a desktop session, or with dbus-run-session -- xvfb-run -a.
Requires tauri-driver and WebKitWebDriver on PATH; uses isolated user data.
"""
import argparse
import base64
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
import urllib.error
import urllib.request


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('application', type=Path)
    parser.add_argument('--driver', default=shutil.which('tauri-driver'))
    parser.add_argument('--port', type=int, default=4446)
    parser.add_argument('--expect-weread', action='store_true', help='check GitHub distribution preinstalled plugin')
    args = parser.parse_args()
    if not args.driver:
        parser.error('install tauri-driver with cargo install tauri-driver --locked')
    application = args.application.resolve(strict=True)
    root = Path(tempfile.mkdtemp(prefix='atreader-linux-e2e-'))
    env = os.environ.copy()
    for key in ('XDG_DATA_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME'):
        env[key] = str(root / key)
    book = root / 'Linux 空格阅读.txt'
    sentence = '这是一段用于原生阅读器验收的内容。'
    book.write_text('第一章 测试\n' + (sentence + '\n') * 400, encoding='utf-8')
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def request(method, path, payload=None):
        data = None if payload is None else json.dumps(payload).encode()
        req = urllib.request.Request(
            f'http://127.0.0.1:{args.port}{path}', data=data, method=method,
            headers={'Content-Type': 'application/json'},
        )
        try:
            with opener.open(req, timeout=40) as response:
                result = json.load(response)['value']
        except urllib.error.HTTPError as error:
            raise RuntimeError(error.read().decode()) from error
        if isinstance(result, dict) and 'error' in result:
            raise RuntimeError(result)
        return result

    def wait_until(check, description, timeout=25):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            result = check()
            if result:
                return result
            time.sleep(.2)
        raise AssertionError(f'timed out: {description}')

    session = None
    with (root / 'driver.log').open('w') as log:
        driver = subprocess.Popen(
            [args.driver, '--port', str(args.port), '--native-port', str(args.port + 1)],
            env=env, stdout=log, stderr=log, start_new_session=True,
        )
        try:
            def driver_ready():
                if driver.poll() is not None:
                    raise RuntimeError('tauri-driver exited; see driver.log')
                try:
                    return request('GET', '/status')
                except (OSError, RuntimeError):
                    return False
            wait_until(driver_ready, 'WebDriver startup')
            result = request('POST', '/session', {'capabilities': {'alwaysMatch': {
                'tauri:options': {'application': str(application), 'args': [str(book)]},
            }}})
            session = result['sessionId']
            prefix = '/session/' + session

            def js(script):
                return request('POST', prefix + '/execute/sync', {'script': script, 'args': []})

            def reader_window():
                for handle in request('GET', prefix + '/window/handles'):
                    request('POST', prefix + '/window', {'handle': handle})
                    if '/local-reader?' in js('return location.href'):
                        return True
                return False
            wait_until(reader_window, 'file association opens main reader')
            wait_until(lambda: js('return !!window.__ATREADER_RUNTIME__'), 'reader ready')
            content = js("return document.querySelector('foliate-paginator').getContents()"
                         ".map(x => x.doc.body.innerText).join('')")
            assert sentence in content, 'TXT contents missing'

            def invoke(command, arguments=None):
                result = request('POST', prefix + '/execute/async', {
                    'script': "const done=arguments[arguments.length-1];"
                              "window.__TAURI__.core.invoke(arguments[0],arguments[1])"
                              ".then(value=>done({value})).catch(error=>done({error:String(error)}))",
                    'args': [command, arguments or {}],
                })
                assert 'error' not in result, result
                return result.get('value')

            if args.expect_weread:
                sources = invoke('get_bookstore_list')
                assert any(source['id'] == 'weread' for source in sources), sources
            settings = invoke('get_settings')
            outcome = invoke('patch_settings', {
                'expectedVersion': settings['_version'],
                'patch': {'global': {'immersiveTitleBar': True}},
            })
            assert outcome['status'] == 'applied', outcome
            wait_until(lambda: js("return !!document.getElementById('wxrd-immersive-titlebar')"),
                       'Linux immersive window controls')
            # Real IPC: unknown actions must still be rejected.
            rejection = request('POST', prefix + '/execute/async', {
                'script': "const done=arguments[arguments.length-1];"
                          "window.__TAURI__.core.invoke('simulate_menu_click',{action:'install_plugin'})"
                          ".then(()=>done(false)).catch(()=>done(true))",
                'args': [],
            })
            assert rejection is True, 'privileged action was accepted'
            js("document.querySelector('[data-action=maximize]').click()")
            js("window.dispatchEvent(new MouseEvent('mousemove',{clientY:1}))")
            time.sleep(.5)
            screenshot = request('GET', prefix + '/screenshot')
            (root / 'reader.png').write_bytes(base64.b64decode(screenshot))
            settings = invoke('get_settings')
            invoke('patch_settings', {'expectedVersion': settings['_version'],
                                     'patch': {'global': {'immersiveTitleBar': False}}})
            wait_until(lambda: js("return !document.getElementById('wxrd-immersive-titlebar')"),
                       'native title bar restored')
            print('PASS: native TXT import/render, Tauri IPC, immersive controls, action rejection, cleanup')
        finally:
            if session:
                try:
                    request('DELETE', '/session/' + session)
                except (OSError, RuntimeError):
                    pass
            try:
                os.killpg(driver.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                driver.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(driver.pid, signal.SIGKILL)
                driver.wait()
            print(f'Native test artifacts: {root}')


if __name__ == '__main__':
    main()

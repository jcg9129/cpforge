"""Deterministic, invented oj.uz HTML and ZIP fixtures. No network access."""
import io
import json
from pathlib import Path
import zipfile

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/ojuz'
URL = 'https://oj.uz/problem/view/APIO14_lamps'
ASSET = 'https://static.oj.uz/problem/0a1b2c/attachment/3d4e5f/lamps.zip'
LIMITS = '<table class="table"><thead><tr><th>Time limit</th><th>Memory limit</th><th># of submissions</th></tr></thead><tbody><tr><td>1500 ms</td><td>512 MiB</td><td>120</td></tr></tbody></table>'
TITLE = '<div class="page-header problem-title"><h1> Two  Lamps <small><span><span class="label label-info">Batch</span></span><button>Compilation commands</button></small></h1></div>'
STATEMENT = '<div id="statement"><div class="problem-statement-pdf"><iframe src="/static/generated/pdfjs/web/viewer.html?file=statement.pdf"></iframe></div></div>'
PANEL = '<div class="panel panel-default"><div class="panel-heading"><i class="fa fa-download">ignored icon</i> Attachments</div><table><thead><tr><th>File name</th><th>Size</th></tr></thead><tbody>{links}</tbody></table></div>'
PAGE = '<html><div id="content"><div class="container"><div class="row"><div class="col-lg-9">' + TITLE + '<div id="view_compilation_commands"><pre>ignore this code</pre></div>' + LIMITS + STATEMENT + '</div><div class="col-lg-3"><div class="panel"><div class="panel-heading">Problem Source</div><a href="/problems/source/example2031">Invented Source</a></div>{panel}</div></div></div></div></html>'


def toml(value):
    if isinstance(value, dict):
        return '{' + ', '.join(k + ' = ' + toml(v) for k, v in value.items()) + '}'
    if isinstance(value, list):
        return '[' + ', '.join(map(toml, value)) + ']'
    return json.dumps(value, ensure_ascii=True)


def archive(entries):
    out = io.BytesIO()
    with zipfile.ZipFile(out, 'w', compression=zipfile.ZIP_DEFLATED) as z:
        for name, data in entries:
            info = zipfile.ZipInfo(name, date_time=(2026, 12, 20, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3  # same header bytes on every OS
            z.writestr(info, data)
    return out.getvalue()


def link(name='lamps.zip', href=ASSET, download=True):
    return f'<tr><td><a href="{href}"' + (f' download="{name}"' if download else '') + f'>{name}</a></td><td>2.71 KiB</td></tr>'


def case(name, *, page=PAGE, links='', data=None, status=200, asset_status=200,
         expected=None, failure=None, reason=None, input_url=URL, asset_url=ASSET, headers=None):
    path = ROOT / name
    path.mkdir(parents=True, exist_ok=True)
    expect = {'identity': 'ojuz:APIO14_lamps', 'url': URL, 'title': 'Two Lamps', 'kind': 'batch',
              'limits': {'time_ms': 1500, 'memory_bytes': 536870912},
              'availability': {'title': True, 'kind': True, 'time_ms': True, 'memory_bytes': True},
              'warnings': ['no_samples'], 'samples': []}
    if expected:
        expect.update(expected)
    if failure:
        expect = {'failure': failure}
        if reason is not None:
            expect['reason'] = reason
    content = page.replace('{panel}', PANEL.format(links=links) if links else '').encode()
    path.joinpath('body-0.html').write_bytes(content)
    exchanges = [{'url': URL, 'status': status, 'headers': headers or [['Content-Type', 'text/html; charset=utf-8']], 'body': 'body-0.html'}]
    if data is not None:
        path.joinpath('body-1.bin').write_bytes(data)
        exchanges.append({'url': asset_url, 'status': asset_status, 'headers': [['Content-Type', 'application/zip']], 'body': 'body-1.bin'})
    if input_url != URL and failure == 'unsupported' and page == '':
        path.joinpath('body-0.html').unlink()
        exchanges = []
    text = f'adapter = "ojuz"\ninput = {toml(input_url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    for exchange in exchanges:
        text += '\n[[exchange]]\n'
        for key, value in exchange.items():
            text += f'{key} = {toml(value)}\n'
        text += 'conditional = false\nbody_encoding = "identity"\n'
    path.joinpath('case.toml').write_text(text, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('markdown-viewpdf', page=PAGE.replace(STATEMENT, '<div id="statement"><div id="markdown-ab12"><p>Invented note</p><p>{{viewpdf:statement_en_US}}</p><pre>not a sample</pre></div></div>'))
    samples = archive([('examples/10.in', b'10\r\n'), ('examples/10.ans', b'100'),
                       ('examples/2.in', b'2\r\n'), ('examples/2.out', '4\u00a0\r'),
                       ('other/unpaired.in', b'ignore'), ('notes.txt', b'ignore')])
    case('plain-pairs', links=link(), data=samples, expected={'warnings': [], 'samples': [{'input': '2\n', 'answer': '4 \n'}, {'input': '10\n', 'answer': '100\n'}], 'attachment': 'body-1.bin'})
    # Same stems in different directories, arbitrary stems and ignored unpaired entries.
    case('directories', links=link(download=False), data=archive([('b/x.in', '31'), ('b/x.out', '961'), ('a/x.in', '23'), ('a/x.ans', '529'), ('extra.out', 'ignored')]), expected={'warnings': [], 'samples': [{'input': '23\n', 'answer': '529\n'}, {'input': '31\n', 'answer': '961\n'}], 'attachment': 'body-1.bin'})
    for index, grader in enumerate(['grader.cpp', 'task.h', 'stub.pas', 'manager.cpp']):
        case('grader-' + str(index), links=link(), data=archive([(f'src/{grader}', b'// invented'), ('example.in', str(51 + index)), ('example.out', str((51 + index) ** 2))]), expected={'warnings': ['grader_task', 'no_samples'], 'attachment': 'body-1.bin'})
    case('empty-zip', links=link(), data=archive([]), expected={'attachment': 'body-1.bin'})
    case('no-pairs', links=link(), data=archive([('notes.txt', b'only a note'), ('unpaired.in', b'73')]), expected={'attachment': 'body-1.bin'})
    case('empty-pair', links=link(), data=archive([('empty.in', b''), ('empty.out', b'')]), expected={'warnings': [], 'samples': [{'input': '', 'answer': ''}], 'attachment': 'body-1.bin'})
    case('first-zip', links=link('statement.pdf', 'https://static.oj.uz/statement.pdf') + link('lamps.ZIP') + link('later.zip', 'https://elsewhere.invalid/later.zip'), data=archive([('readme', b'first archive')]), expected={'attachment': 'body-1.bin'})
    encoded = ASSET.replace('lamps.zip', 'lamps%20set.zip')
    case('encoded-name', links=link('lamps set.ZIP', encoded), asset_url=encoded, data=archive([('readme.txt', b'encoded name only')]), expected={'attachment': 'body-1.bin'})
    case('non-zip', links=link('statement.pdf', 'https://static.oj.uz/statement.pdf'))
    case('zip-404', links=link(), data=b'missing', asset_status=404, expected={'warnings': ['attachment_unavailable', 'no_samples']})
    damaged = bytearray(archive([('crc.in', b'82'), ('crc.out', b'6724')]))
    payload = 30 + int.from_bytes(damaged[26:28], 'little') + int.from_bytes(damaged[28:30], 'little')
    damaged[payload] ^= 0x80
    case('crc-failure', links=link(), data=damaged, expected={'warnings': ['attachment_unavailable', 'no_samples']})
    # The archive is saved whole, so a damaged entry refuses it even when it holds no samples.
    for name, entries in [('grader-crc-failure', [('grader.cpp', b'int main() { return 0; }\n'), ('lamps.h', b'int lamps();\n')]), ('unpaired-crc-failure', [('readme.txt', b'notes only, no sample pairs\n')])]:
        broken = bytearray(archive(entries))
        start = 30 + int.from_bytes(broken[26:28], 'little') + int.from_bytes(broken[28:30], 'little')
        broken[start] ^= 0x80
        case(name, links=link(), data=broken, expected={'warnings': ['attachment_unavailable', 'no_samples']})
    case('ambiguous-partner', links=link(), data=archive([('ambiguous.in', b'83'), ('ambiguous.out', b'6889'), ('ambiguous.ans', b'other')]), expected={'warnings': ['attachment_unavailable', 'no_samples']})
    case('non-utf8-sample', links=link(), data=archive([('bytes.in', b'\xff'), ('bytes.out', b'84')]), expected={'warnings': ['attachment_unavailable', 'no_samples']})
    case('large-sample', links=link(), data=archive([('large.in', b'x' * (8 * 1024 * 1024 + 1)), ('large.out', b'other')]), expected={'warnings': ['attachment_unavailable', 'no_samples']})
    case('corrupt-zip', links=link(), data=b'PK\x03\x04broken archive', expected={'warnings': ['attachment_unavailable', 'no_samples']})
    case('zip-201', links=link(), data=b'not accepted', asset_status=201, expected={'warnings': ['attachment_unavailable', 'no_samples']})
    for name, href in [('wrong-host', ASSET.replace('static.oj.uz', 'elsewhere.invalid')), ('http-asset', ASSET.replace('https:', 'http:')), ('bad-path', ASSET.replace('/attachment/', '/files/')), ('asset-query', ASSET + '?x=1'), ('asset-fragment', ASSET + '#x')]:
        case(name, links=link(href=href), failure='parser_failure', reason='attachment')
    case('output-only', page=PAGE.replace('>Batch<', '>Output only<'), expected={'kind': 'output_only'})
    for kind in ['Interactive', 'Communication', 'Unknown']:
        case(kind.lower(), page=PAGE.replace('>Batch<', f'>{kind}<'), failure='unsupported', reason='kind')
    case('missing-kind', page=PAGE.replace('label label-info', 'ignored'), failure='unsupported', reason='kind')
    case('sec-kib', page=PAGE.replace('1500 ms', '1.25 sec').replace('512 MiB', '4096 KiB'), expected={'limits': {'time_ms': 1250, 'memory_bytes': 4194304}})
    case('s-kb', page=PAGE.replace('1500 ms', '0.75 s').replace('512 MiB', '1024 KB'), expected={'limits': {'time_ms': 750, 'memory_bytes': 1048576}})
    case('mb', page=PAGE.replace('512 MiB', '64 MB'), expected={'limits': {'time_ms': 1500, 'memory_bytes': 67108864}})
    for name, time, mem in [('invalid-limits', 'fast', 'plenty'), ('fraction-ms-memory', '1.5 ms', '1.5 MiB'), ('zero-limits', '0 ms', '0 KB'), ('overflow-limits', '999999999999999999999 sec', '99999999999999999999 MB')]:
        case(name, page=PAGE.replace('1500 ms', time).replace('512 MiB', mem), expected={'limits': {}, 'availability': {'title': True, 'kind': True, 'time_ms': False, 'memory_bytes': False}, 'warnings': ['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}', 'no_samples']})
    for name, title in [('empty-title', ''), ('long-title', 'x' * 1025)]:
        expected = {'availability': {'title': False, 'kind': True, 'time_ms': True, 'memory_bytes': True}, 'warnings': ['title_unparsed', 'no_samples']}
        case(name, page=PAGE.replace(' Two  Lamps ', title), expected=expected)
        p = ROOT / name / 'case.toml'
        p.write_text(p.read_text(encoding='utf-8').replace('title = "Two Lamps", ', ''), encoding='utf-8', newline='\n')
    for name, page in [('missing-title', PAGE.replace(TITLE, '')), ('duplicate-title', PAGE.replace(TITLE, TITLE * 2)), ('missing-h1', PAGE.replace('<h1>', '<h2>').replace('</h1>', '</h2>')), ('duplicate-limits', PAGE.replace(LIMITS, LIMITS * 2)), ('missing-statement', PAGE.replace(STATEMENT, '')), ('duplicate-statement', PAGE.replace(STATEMENT, STATEMENT * 2))]:
        case(name, page=page, failure='unrecognized', reason='markers')
    case('unknown-200', page='<div class="error-page"><h1>404</h1><h3>404 Not Found</h3><p>Invented missing ID</p></div>', failure='not_found')
    case('unknown-http', page='', status=404, failure='not_found')
    case('challenge', page='<html><div id="challenge-running">Invented challenge</div></html>', failure='challenge')
    case('login', page='', status=302, headers=[['Location', 'https://oj.uz/login']], failure='auth_required')
    case('www-locale', input_url='http://www.oj.uz/problem/view/APIO14_lamps?locale=en_US')
    unsupported = ['/problems', '/problems/source/example2031', '/problem/submit/APIO14_lamps', '/problem/statistics/APIO14_lamps', '/submissions', '/contests', '/problem/view/', '/problem/view/' + 'x' * 65, '/problem/view/a-b', '/problem/view/%41', '/problem/view/a/extra', '/problem/view/a/', '/problem/view/a//']
    for i, path in enumerate(unsupported):
        case(f'unsupported-{i:02}', input_url='https://oj.uz' + path, page='', failure='unsupported', reason='url')


if __name__ == '__main__':
    main()

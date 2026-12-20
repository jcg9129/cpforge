"""Rebuild synthetic SPOJ pages from Competitive Companion's marker shapes.

No network or site prose. Real pages remain pending (Cloudflare challenge).
"""
from pathlib import Path

from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "spoj"
URL = "https://www.spoj.com/problems/TEST/"
PAIR = [("17 25\n", "42\n")]


def page(blocks=None, *, heading="Example", time="1s", memory="1536MB", code="TEST", prose=""):
    if blocks is None:
        blocks = ["<b>Input:</b>\n17 25\n\n<b>Output:</b>\n42\n"]
    return ('<!doctype html><meta charset="utf-8"><h1 id="problem-name">'
            + code + ' - Synthetic Sum</h1><nav>Resource: archive</nav>'
            + '<table id="problem-meta"><tr><td>Time limit:</td><td>' + time + '</td></tr>'
            + '<tr><td>Memory limit:</td><td>' + memory + '</td></tr>'
            + '<tr><td>Resource:</td><td>Output archive</td></tr></table>'
            + '<div id="problem-body"><p>' + prose + '</p>'
            + (f'<h3>{heading}</h3>' if heading else '')
            + ''.join('<pre>' + text + '</pre>' for text in blocks) + '</div>')


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1000,
         memory_bytes=1536 << 20, kind="batch", failure=None, reason=None,
         status=200, headers=None, url=URL, wire=True):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {"failure": failure, "reason": reason or ""}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs), "sample pairs must be distinct"
        expect = {"identity": "spoj:TEST", "url": URL, "title": "Synthetic Sum", "kind": kind,
                  "limits": {key: value for key, value in [("time_ms", time_ms), ("memory_bytes", memory_bytes)] if value is not None},
                  "availability": {"title": True, "kind": True, "time_ms": time_ms is not None,
                                   "memory_bytes": memory_bytes is not None},
                  "warnings": warnings or [], "samples": [{"input": a, "answer": b} for a, b in pairs]}
    record = f'adapter = "spoj"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        (directory / 'body-0.html').write_bytes((page() if raw is None else raw).encode('utf-8'))
        exchange = {"url": URL, "conditional": False, "status": status,
                    "headers": headers if headers is not None else [["Content-Type", "text/html; charset=utf-8"]],
                    "body": "body-0.html", "body_encoding": "identity"}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('single-br', page(['<b>iNpUt:</b><br>17 25<br><b>oUtPuT:</b><br>42']))
    case('single-whitespace', page(['\nInput:\n\n  5 \t\n\n  6  \n\nOutput:\n\n  11  \n\n']),
         pairs=[('  5 \t\n\n  6  \n', '  11  \n')])
    case('two-blocks', page(['17 25\n', '42\n']))
    case('inner-label-text', page(['17\ninput:\n25', '42']), pairs=[('17\ninput:\n25\n', '42\n')])
    case('four-blocks', page(['Input:\n8 9', 'Output:\n17', 'Input:\n4 6', 'Output:\n10']),
         pairs=[('8 9\n', '17\n'), ('4 6\n', '10\n')])
    for i, heading in enumerate(['Example Input', 'Sample', 'sAmPlE InPuT', 'eXaMpLe']):
        case(f'heading-{i}', page(heading=heading))
    case('range-time', page(time='1s-2s'), time_ms=2000)
    case('reverse-range', page(time='2s-1s'), time_ms=2000)
    case('decimal-time', page(time='0.5s'), time_ms=500)
    for name, time in [('fractional-ms', '0.0005s'), ('range-invalid', '1s-bad'),
                       ('zero-time', '0s'), ('missing-time', 'unknown')]:
        case(name, page(time=time), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for field, warning in [('Time limit:', 'time_ms'), ('Memory limit:', 'memory_bytes')]:
        key = 'time' if warning == 'time_ms' else 'memory'
        missing = page().replace(field, 'Other:')
        duplicate = page().replace('</table>', f'<tr><td>{field}1s</td></tr></table>')
        for variant, raw in [('missing', missing), ('duplicate', duplicate)]:
            case(f'{variant}-{key}-row', raw, **{warning: None}, warnings=[f'limits_unparsed{{{warning}}}'])
    case('memory-unparsed', page(memory='unknown'), memory_bytes=None,
         warnings=['limits_unparsed{memory_bytes}'])
    case('code-mismatch', page(code='OTHER'), failure='unrecognized', reason='markers')
    for marker in ['problem-name', 'problem-meta', 'problem-body']:
        case('missing-' + marker, page().replace(f'id="{marker}"', 'id="other"'),
             failure='unrecognized', reason='markers')
        # Appending a marker exercises cardinality without replacing the valid page.
        tag = 'table' if marker == 'problem-meta' else 'div'
        case('duplicate-' + marker, page() + f'<{tag} id="{marker}"></{tag}>',
             failure='unrecognized', reason='markers')
    for name, raw in [
        ('odd-blocks', page(['1', '2', '3'])),
        ('no-labels', page(['17 25\n42'])),
        ('only-input', page(['Input:\n17 25'])),
        ('only-output', page(['Output:\n42'])),
        ('reversed-labels', page(['Output:\n42\nInput:\n17 25'])),
        ('duplicate-labels', page(['Input:\n1\nInput:\n2\nOutput:\n3'])),
        ('ambiguous-label', page(['Input Output:\n1\nOutput:\n2'])),
        ('paired-reversed-labels', page(['Output:\n1', 'Input:\n2'])),
        ('no-heading', page(heading='')),
        ('no-blocks', page([])),
        ('nested-blocks', page([]).replace('</div>', '<section><pre>1</pre><pre>2</pre></section></div>')),
    ]:
        case(name, raw, pairs=[], warnings=['no_samples', 'samples_unparsed'])
    case('before-heading', page().replace('<h3>Example</h3>', '<pre>ignored</pre><h3>Example</h3>'))
    case('interactive', page(['bad'], prose='This is an interactive problem.'), kind='interactive',
         pairs=[], warnings=['interactive_samples_skipped'])
    case('hints', page(prose='Allow absolute error. Print any valid answer.'),
         warnings=['tolerance_hint', 'multiple_answers_hint'])
    raw = ['\r\n  <b>Input:</b>\r\n\r\n  A\t &amp;\u00a0B<br>C&#13;D  \r\n \t\r\n',
           '\nOutput:\n\n λ  \n\n']
    case('canonical-bytes', page(raw), pairs=[('  A\t & B\nC\nD  \n', ' λ  \n')])
    case('empty-sides', page(['Input:\n\n', 'Output:\n\n']), pairs=[('', '')])
    case('single-empty-input', page(['Input:\n\nOutput:\n42']), pairs=[('', '42\n')])
    for count in [64, 65]:
        pairs = [(f'{i} 2\n', f'{i + 2}\n') for i in range(count)]
        case(f'samples-{count}', page([side for pair in pairs for side in pair]), pairs=pairs,
             **({'failure': 'parser_failure', 'reason': 'too_many_samples'} if count > 64 else {}))
    case('http-404', 'missing', status=404, failure='not_found')
    case('challenge-403', '<title>Just a moment...</title>', status=403, failure='challenge')
    case('challenge-title', '<title>Just a moment...</title>', failure='challenge')
    case('login-redirect', '', status=302, headers=[['Location', '/login']], failure='auth_required')
    for target in ['/status', '/ranks', '/submit/TEST/']:
        case('redirect-' + target.split('/')[1], '', status=302, headers=[['Location', target]],
             failure='unrecognized', reason='redirect')
    case('bare-host', url='http://spoj.com/problems/TEST?x=1#sample')
    for i, path in enumerate(['/', '/status', '/ranks', '/submit/TEST/', '/contests/',
                              '/problems/classical/', '/problems/test/', '/problems/',
                              '/problems/TOOLONG99/', '/problems/A-B/', '/problems/TEST/more',
                              '/problems/TEST//', '/problems/é/', '/login']):
        case(f'unsupported-{i:02}', url='https://www.spoj.com' + path, wire=False,
             failure='unsupported', reason='url')
    case('unsupported-host', url='https://other.spoj.com/problems/TEST/', wire=False,
         failure='unsupported', reason='url')


if __name__ == '__main__':
    main()

"""Rebuild NZOI Training synthetic HTML, written from the task's marker description only."""
import html
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/nzoi'
ID = '1040'
URL = f'https://train.nzoi.org.nz/problems/{ID}'
PAIRS = [('3 4\n', '7\n'), ('10 20\n', '30\n')]
HEADER = [('Input', 'Standard Input (stdin)'), ('Output', 'Standard Output (stdout)'),
          ('Memory limit', '256 megabytes'), ('Time limit', '1.0 seconds')]
STATEMENT = ('<h2 id="input">Input</h2><p>The first line holds the lantern counts of two streets.</p>'
             '<h2 id="output">Output</h2><p>Print the total number of lanterns.</p>')
ERROR_404 = ("<!DOCTYPE html><html><head><title>The page you were looking for doesn't exist (404)</title></head>"
             '<body class="rails-default-error-page"><div class="dialog"><div>'
             "<h1>The page you were looking for doesn't exist.</h1>"
             '<p>You may have mistyped the address or the page may have moved.</p></div></div></body></html>')


def pre(text):
    """Pygments output: an empty span, then one span per line, each ending in a newline."""
    spans = ''.join(f'<span id="line-{j}">{html.escape(line, quote=False)}</span>'
                    for j, line in enumerate(text.splitlines(keepends=True), 1))
    return f'<pre><span></span>{spans}</pre>'


def side(kind, k, text, heading=None):
    heading = f'Sample {kind} {k}' if heading is None else heading
    return f'<div class="{kind.lower()}"><h3>{heading}</h3><div class="highlight">{pre(text)}</div></div>'


def item(k, a, b):
    return '<li>' + side('Input', k, a) + '\n' + side('Output', k, b) + '</li>\n'


def sample_list(pairs):
    return '<ul class="samples">\n' + ''.join(item(k, a, b) for k, (a, b) in enumerate(pairs, 1)) + '</ul>'


def header_lines(header):
    return ''.join(f'<b>{label}: </b>{value}<br />\n' for label, value in header)


def page(*, title='Lantern Counting', header=None, statement=STATEMENT, pairs=PAIRS, samples=None):
    if samples is None:
        samples = '' if pairs is None else sample_list(pairs)
    return ('<!DOCTYPE html>\n<html lang="en"><head><meta charset="utf-8"><title> - NZOI Training</title></head>\n'
            '<body><div id="nav"><a id="sign_in" href="/accounts/sign_in">Sign in</a></div>\n'
            f'<div id="main-page-title-box"><h1>{html.escape(title)}</h1></div>\n'
            '<div id="main-container">\n' + header_lines(HEADER if header is None else header) +
            '<ul class="tab_menu"><li id="statement">Statement</li><li id="submit">Submit</li></ul>\n'
            f'<div class="tab_box">\n<div class="statement">{statement}</div>\n{samples}\n</div>\n</div>\n</body></html>\n')


def limits(**changes):
    header = []
    for label, value in HEADER:
        header.append((label, changes.get(label.split()[0].lower(), value)))
    return header


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1000, memory_bytes=268435456,
         title='Lantern Counting', failure=None, reason='', url=URL, wire=True, exchanges=None, source=URL):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIRS if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': f'nzoi:{ID}', 'url': URL, 'kind': 'batch',
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None,
                                   'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
    record = f'adapter = "nzoi"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        if exchanges is None:
            exchanges = [(source, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_bytes(body.encode('utf-8'))
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def formula(tex):
    escaped = html.escape(tex, quote=False)
    return (f'<span class="MathJax_Preview" style=""><span class="js_only">{escaped}</span>'
            f'<noscript>{escaped}</noscript></span><script type="math/tex">{tex}</script>')


def main():
    case('ordinary')
    case('http-input', url=URL.replace('https:', 'http:') + '/?ref=list#statement')
    case('multiline-pygments', page(pairs=[('3\n1 2 3\n', '6\n'), ('2\nx < y & z\n', '1\n')]),
         pairs=[('3\n1 2 3\n', '6\n'), ('2\nx < y & z\n', '1\n')])
    case('canonical-bytes', page(samples='<ul class="samples"><li>' + side('Input', 1, 'a\n').replace(
        '<span id="line-1">a\n</span>', '<span id="line-1">a&nbsp;b&amp;c</span>') + side('Output', 1, '1\n') + '</li></ul>'),
         pairs=[('a b&c\n', '1\n')])
    case('empty-output', page(pairs=[('5\n', '')]), pairs=[('5\n', '')])
    case('mathjax-tolerance', page(statement=STATEMENT + '<p>Let ' + formula('x_i > 0') + ' be the brightness; the '
                                   'answer is accepted when its absolute error is at most ' + formula('10^{-6}') + '.</p>'),
         warnings=['tolerance_hint'])
    case('preview-dropped', page(statement=STATEMENT + '<p>Let <span class="MathJax_Preview" style="">absolute error'
                                 '</span><script type="math/tex">e</script> be small.</p>'))
    case('multiple-answers', page(statement=STATEMENT + '<p>Print any valid answer.</p>'),
         warnings=['multiple_answers_hint'])
    case('interactive-word-stays-batch', page(statement=STATEMENT + '<p>This is not an interactive problem.</p>'))
    case('statement-sample-heading', page(statement=STATEMENT + '<h3>Sample Input 1:</h3><pre><code>9 9\n</code></pre>'
                                          '<h3>Sample One</h3><p>The streets have nine lanterns each.</p>',
                                          pairs=[('2 5\n', '7\n')]), pairs=[('2 5\n', '7\n')])
    case('no-samples', page(pairs=None), pairs=[], warnings=['no_samples'])
    case('empty-sample-list', page(samples='<ul class="samples"></ul>'), pairs=[], warnings=['no_samples'])
    case('half-second', page(header=limits(time='0.5 seconds')), time_ms=500)
    case('two-and-a-half-seconds', page(header=limits(time='2.5 seconds')), time_ms=2500)
    case('singular-units', page(header=limits(time='1 second', memory='1 megabyte')), time_ms=1000, memory_bytes=1 << 20)
    case('memory-64', page(header=limits(memory='64 megabytes')), memory_bytes=64 << 20)
    case('memory-100', page(header=limits(memory='100 megabytes')), memory_bytes=100 << 20)
    case('no-io-lines', page(header=HEADER[2:]))
    for name, field, value in [('unknown-time-unit', 'time', '1.0 minutes'), ('sub-millisecond-time', 'time', '0.0005 seconds'),
                               ('zero-time', 'time', '0.0 seconds'), ('bare-time', 'time', '1.0'),
                               ('overflow-time', 'time', '9' * 30 + ' seconds'), ('negative-time', 'time', '-1 seconds')]:
        case(name, page(header=limits(**{field: value})), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for name, value in [('unknown-memory-unit', '256 kilobytes'), ('fractional-memory', '1.5 megabytes'),
                        ('zero-memory', '0 megabytes'), ('bare-memory', '256'), ('overflow-memory', '9' * 30 + ' megabytes')]:
        case(name, page(header=limits(memory=value)), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('missing-time-label', page(header=[h for h in HEADER if h[0] != 'Time limit']), failure='unrecognized', reason='markers')
    case('missing-memory-label', page(header=[h for h in HEADER if h[0] != 'Memory limit']), failure='unrecognized', reason='markers')
    case('duplicate-memory-label', page(header=HEADER + [('Memory limit', '128 megabytes')]), failure='unrecognized', reason='markers')
    case('duplicate-time-label', page(header=HEADER + [('Time limit', '2.0 seconds')]), failure='unrecognized', reason='markers')
    case('file-io-input', page(header=limits_io(input='sums.in')), failure='unsupported', reason='file_io')
    case('file-io-output', page(header=limits_io(output='sums.out')), failure='unsupported', reason='file_io')
    case('empty-io-value', page(header=limits_io(input='')), failure='unsupported', reason='file_io')
    case('missing-title-box', page().replace('id="main-page-title-box"', 'id="other-box"'), failure='unrecognized', reason='markers')
    case('duplicate-title-box', page().replace('<div id="main-container">', '<div id="main-page-title-box"><h1>Other</h1></div>\n<div id="main-container">'),
         failure='unrecognized', reason='markers')
    case('duplicate-title-heading', page().replace('</h1></div>', '</h1><h1>Other</h1></div>', 1), failure='unrecognized', reason='markers')
    case('missing-container', page().replace('id="main-container"', 'id="other-container"'), failure='unrecognized', reason='markers')
    case('missing-statement', page().replace('<div class="statement">', '<div class="prose">'), failure='unrecognized', reason='markers')
    case('statement-outside-tab-box', page().replace('<div class="tab_box">', '<div class="other_box">'), failure='unrecognized', reason='markers')
    case('title-entities', page(title="  Chris' \n  Lanterns  "), title="Chris' Lanterns")
    case('title-unicode', page(title='Ōtākou Lanterns (Part 1.5)'), title='Ōtākou Lanterns (Part 1.5)')
    case('title-empty', page(title=''), title=None, warnings=['title_unparsed'])
    case('title-long', page(title='z' * 1025), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='z' * 1024), title='z' * 1024)
    broken_li = item(1, *PAIRS[0]).replace(side('Output', 1, PAIRS[0][1]), '')
    case('sample-output-missing', page(samples=f'<ul class="samples">\n{broken_li}</ul>'), failure='parser_failure', reason='pairing')
    case('sample-input-missing', page(samples='<ul class="samples"><li>' + side('Output', 1, '7\n') + '</li></ul>'),
         failure='parser_failure', reason='pairing')
    case('sample-wrong-number', page(samples='<ul class="samples"><li>' + side('Input', 2, '3 4\n') + side('Output', 1, '7\n') + '</li></ul>'),
         failure='parser_failure', reason='pairing')
    case('sample-skipped-number', page(samples='<ul class="samples">' + item(1, *PAIRS[0]) + item(3, *PAIRS[1]) + '</ul>'),
         failure='parser_failure', reason='pairing')
    case('sample-heading-mismatch', page(samples='<ul class="samples"><li>' + side('Input', 1, '3 4\n') + side('Output', 1, '7\n', 'Sample Input 1') + '</li></ul>'),
         failure='parser_failure', reason='pairing')
    case('sample-missing-pre', page().replace(pre(PAIRS[0][1]), ''), failure='parser_failure', reason='pairing')
    case('sample-two-pres', page().replace(pre(PAIRS[0][1]), pre(PAIRS[0][1]) * 2), failure='parser_failure', reason='pairing')
    case('sample-two-inputs', page(samples='<ul class="samples"><li>' + side('Input', 1, '3 4\n') + side('Input', 1, '3 5\n') + side('Output', 1, '7\n') + '</li></ul>'),
         failure='parser_failure', reason='pairing')
    case('two-sample-lists', page(samples=sample_list(PAIRS) + sample_list(PAIRS[:1])), failure='unrecognized', reason='markers')
    for count in (64, 65):
        many = [(f'{i} {i + 1}\n', f'{2 * i + 1}\n') for i in range(1, count + 1)]
        if count == 65:
            case(f'samples-{count}', page(pairs=many), failure='parser_failure', reason='too_many_samples')
        else:
            case(f'samples-{count}', page(pairs=many), pairs=many)
    case('http-404', exchanges=[(URL, 404, [], ERROR_404)], failure='not_found')
    case('login-redirect', exchanges=[(URL, 302, [['Location', '/accounts/sign_in']], '')], failure='auth_required')
    case('other-problem-redirect', exchanges=[(URL, 302, [['Location', '/problems/1041']], '')], failure='unrecognized', reason='redirect')
    case('submit-redirect', exchanges=[(URL, 302, [['Location', f'/problems/{ID}/submit']], '')], failure='unrecognized', reason='redirect')
    case('same-identity-redirect', exchanges=[(URL, 302, [['Location', URL + '/']], ''), (URL + '/', 200, [], page())])
    case('offsite-redirect', exchanges=[(URL, 302, [['Location', 'https://other.host/problems/1040']], '')], failure='network', reason='redirect_offsite')
    for status in (200, 403):
        case(f'challenge-{status}', exchanges=[(URL, status, [], '<title>Just a moment...</title>')], failure='challenge')
    case('no-markers', '<body>Archive unavailable</body>', failure='unrecognized', reason='markers')
    for name, path in [('contest', '/contests/176'), ('contest-trailing-slash', '/contests/176/'),
                       ('contest-problem', '/contests/176/problems/1532'), ('contest-current', '/contests/current')]:
        case(name, url='https://train.nzoi.org.nz' + path, wire=False, failure='unsupported', reason='contest_no_parser')
    for name, path in [('submit-path', f'/problems/{ID}/submit'), ('files-path', f'/problems/{ID}/files'),
                       ('problem-list', '/problems'), ('accounts-path', '/accounts/sign_in'), ('upcoming-path', '/upcoming'),
                       ('past-path', '/past'), ('root-path', '/'), ('contest-list', '/contests'),
                       ('invalid-id', '/problems/01040'), ('zero-id', '/problems/0'), ('long-id', '/problems/1000000'),
                       ('double-slash', f'/problems/{ID}//')]:
        case(name, url='https://train.nzoi.org.nz' + path, wire=False, failure='unsupported', reason='url')


def limits_io(input='Standard Input (stdin)', output='Standard Output (stdout)'):
    return [('Input', input), ('Output', output)] + HEADER[2:]


if __name__ == '__main__':
    main()

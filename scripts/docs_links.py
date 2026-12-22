#!/usr/bin/env python3
"""Check built HTML links and fragments offline, including image dependencies."""
from html.parser import HTMLParser
from pathlib import Path
import sys
from urllib.parse import unquote, urlsplit


class Page(HTMLParser):
    def __init__(self, text):
        super().__init__(convert_charrefs=True)
        self.ids, self.links = set(), []
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if 'id' in attrs:
            self.ids.add(attrs['id'])
        if tag == 'a' and attrs.get('name'):
            self.ids.add(attrs['name'])
        for key in ('href', 'src'):
            if attrs.get(key):
                self.links.append(attrs[key])


def check(root):
    root = root.resolve()
    pages = {path: Page(path.read_text(encoding='utf-8')) for path in root.rglob('*.html')}
    errors = []
    for path, page in pages.items():
        for link in page.links:
            url = urlsplit(link)
            if url.scheme or url.netloc:
                continue
            part = unquote(url.path)
            if part.startswith('/cpforge/'):
                target = root / part[len('/cpforge/'):]
            elif part.startswith('/'):
                errors.append(f'{path.name}: link outside site base: {link}')
                continue
            else:
                target = path.parent / part if part else path
            target = target.resolve()
            if not target.is_relative_to(root):
                errors.append(f'{path.name}: link escapes site: {link}')
                continue
            if target.is_dir():
                target /= 'index.html'
            if not target.is_file():
                errors.append(f'{path.name}: missing target: {link}')
            elif url.fragment and target in pages and unquote(url.fragment) not in pages[target].ids:
                errors.append(f'{path.name}: missing fragment: {link}')
    return sorted(set(errors))


if __name__ == '__main__':
    errors = check(Path(sys.argv[1]))
    if errors:
        raise SystemExit('\n'.join(errors))
    print('Internal HTML links and fragments: OK')

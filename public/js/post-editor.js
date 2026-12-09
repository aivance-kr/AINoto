// TinyMCE 초기화 (설치형: /public/vendor/tinymce, CDN 미사용). 서버가 저장 전에 ammonia 로 다시 정화한다.
(function () {
  if (!window.tinymce) return;
  tinymce.init({
    selector: 'textarea[data-editor="tinymce"]',
    base_url: '/public/vendor/tinymce',
    suffix: '.min',
    license_key: 'gpl',
    promotion: false,
    branding: false,
    height: 420,
    menubar: false,
    plugins: 'link lists table code image',
    toolbar: 'undo redo | blocks | bold italic underline strikethrough | bullist numlist blockquote | link image table | code',
    block_formats: '본문=p; 제목 1=h1; 제목 2=h2; 제목 3=h3; 제목 4=h4',
    relative_urls: false,
    convert_urls: false,
    // 폼 제출 시 에디터 내용을 textarea 로 되돌린다(기본 동작이지만 명시)
    setup: function (ed) { ed.on('change', function () { ed.save(); }); }
  });
})();

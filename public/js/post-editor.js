// TinyMCE 초기화 (설치형: /public/vendor/tinymce, CDN 미사용). 서버가 저장 전에 ammonia 로 다시 정화한다.
(function () {
  if (!window.tinymce) return;
  // data-images="off" 인 편집기(동적 페이지)는 이미지 버튼·업로드를 끈다
  var src0 = document.querySelector('textarea[data-editor="tinymce"]');
  var noImages = !!src0 && src0.getAttribute('data-images') === 'off';
  // data-styles="on"(운영자 페이지)은 본문의 <style> 을 보존한다
  var keepStyle = !!src0 && src0.getAttribute('data-styles') === 'on';
  tinymce.init({
    selector: 'textarea[data-editor="tinymce"]',
    base_url: '/public/vendor/tinymce',
    suffix: '.min',
    license_key: 'gpl',
    promotion: false,
    branding: false,
    height: 420,
    valid_children: keepStyle ? '+body[style],+div[style]' : '',
    menubar: false,
    plugins: noImages ? 'link lists table code' : 'link lists table code image',
    toolbar: noImages
      ? 'undo redo | blocks | bold italic underline strikethrough | bullist numlist blockquote | link table | code'
      : 'undo redo | blocks | bold italic underline strikethrough | bullist numlist blockquote | link image table | code',
    block_formats: '본문=p; 제목 1=h1; 제목 2=h2; 제목 3=h3; 제목 4=h4',
    // 이미지 업로드: POST /upload/image (CSRF 헤더), 응답 {location}
    automatic_uploads: !noImages,
    images_file_types: 'jpg,jpeg,png,gif,webp',
    images_upload_handler: function (blob) {
      return new Promise(function (resolve, reject) {
        var fd = new FormData();
        fd.append('file', blob.blob(), blob.filename());
        // 서버가 게시판 쓰기 권한을 확인한다(#102)
        var src = document.querySelector('textarea[data-editor="tinymce"]');
        fd.append('board', (src && src.getAttribute('data-board')) || '');
        var token = '';
        try { token = JSON.parse(document.body.getAttribute('hx-headers'))['X-CSRF-TOKEN']; } catch (e) {}
        fetch('/upload/image', { method: 'POST', headers: { 'X-CSRF-TOKEN': token }, body: fd, credentials: 'same-origin' })
          .then(function (r) { return r.json().catch(function () { return {}; }).then(function (j) { return { ok: r.ok, j: j }; }); })
          .then(function (x) {
            if (x.ok && x.j.location) resolve(x.j.location);
            else reject({ message: x.j.error || '이미지 업로드에 실패했습니다.', remove: true });
          })
          .catch(function () { reject({ message: '이미지 업로드에 실패했습니다.', remove: true }); });
      });
    },
    // 편집기 iframe 본문 서체를 활성 테마의 본문(서체·크기·행간·색)과 동일하게 맞춘다(#251)
    content_style: (function () {
      var cs = getComputedStyle(document.body);
      var esc = function (v) { return String(v).replace(/[<>{}]/g, ''); };
      return 'body{font-family:' + esc(cs.fontFamily) + ';font-size:' + esc(cs.fontSize) + ';line-height:' + esc(cs.lineHeight) +
        ';color:' + esc(cs.color) + ';margin:12px}';
    })(),
    relative_urls: false,
    convert_urls: false,
    // 폼 제출 시 에디터 내용을 textarea 로 되돌린다(기본 동작이지만 명시)
    setup: function (ed) { ed.on('change', function () { ed.save(); }); }
  });
})();

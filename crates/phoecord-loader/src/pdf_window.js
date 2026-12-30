// PdfPreview's window on macOS: the PDF on the standard input in the system's viewer (PDFKit).
// Arguments: the window's title, its width and height. It fails when there is
// nothing to show, and ends well once the window is closed.
ObjC.import('Cocoa');
ObjC.import('Quartz');

// What clicked links and "remote" actions of the file reach: nothing.
ObjC.registerSubclass({
  name: 'PhoeCordPdfGuard',
  superclass: 'NSObject',
  protocols: ['NSApplicationDelegate'],
  methods: {
    'PDFViewWillClickOnLink:withURL:': { types: ['void', ['id', 'id']], implementation: () => {} },
    'PDFViewOpenPDF:forRemoteGoToAction:': { types: ['void', ['id', 'id']], implementation: () => {} },
    'applicationShouldTerminateAfterLastWindowClosed:': {
      types: ['bool', ['id']],
      implementation: () => true,
    },
  },
});

function run([title, width, height]) {
  const data = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
  const file = $.PDFDocument.alloc.initWithData(data);
  if (file.isNil()) throw new Error('not a PDF');
  const app = $.NSApplication.sharedApplication;
  const guard = $.PhoeCordPdfGuard.alloc.init;
  app.setActivationPolicy($.NSApplicationActivationPolicyAccessory);
  app.delegate = guard;

  // The keys of the window: without a menu it has none.
  const menu = $.NSMenu.alloc.init;
  const item = $.NSMenuItem.alloc.init;
  const keys = $.NSMenu.alloc.init;
  for (const [name, action, key] of [
    ['Copy', 'copy:', 'c'],
    ['Select All', 'selectAll:', 'a'],
    ['Zoom In', 'zoomIn:', '+'],
    ['Zoom Out', 'zoomOut:', '-'],
    ['Print', 'print:', 'p'],
    ['Close', 'performClose:', 'w'],
  ]) {
    keys.addItemWithTitleActionKeyEquivalent(name, action, key);
  }
  item.submenu = keys;
  menu.addItem(item);
  app.mainMenu = menu;

  const free = $.NSScreen.mainScreen.visibleFrame.size;
  const size = $.NSMakeRect(0, 0, Math.min(+width, free.width), Math.min(+height, free.height - 40));
  const style =
    $.NSWindowStyleMaskTitled |
    $.NSWindowStyleMaskClosable |
    $.NSWindowStyleMaskMiniaturizable |
    $.NSWindowStyleMaskResizable;
  const window = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(
    size,
    style,
    $.NSBackingStoreBuffered,
    false,
  );
  window.releasedWhenClosed = false;
  window.title = title;
  const view = $.PDFView.alloc.initWithFrame(size);
  view.autoScales = true;
  view.delegate = guard;
  view.document = file;
  window.contentView = view;
  window.center;
  window.makeKeyAndOrderFront(null);
  window.makeFirstResponder(view);
  app.activateIgnoringOtherApps(true);
  app.run;
}

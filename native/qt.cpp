// A Qt 6 C++ osztályainak kötése. A GUI-szál sorban adja át a jeleket
// a Rustnak, ezért egy késői Chromium callback sem tart Rust-mutatót.
#include "Main.h"
#include "Drawer.h"
#include "Quick.h"
#include "painting.h"
#include <QtWidgets/QtWidgets>
#include <QtNetwork/QLocalServer>
#include <QtNetwork/QLocalSocket>
#include <QtWebEngineWidgets/QWebEngineView>
#include <QtWebEngineCore/QWebEngineProfile>
#include <QtWebEngineCore/QWebEngineScript>
#include <QtWebEngineCore/QWebEngineSettings>
#include <QtWebEngineCore/QWebEnginePermission>
#include <QtWebEngineCore/QWebEngineUrlRequestInterceptor>
#include <memory>
#include <map>
#include <atomic>
#include <mutex>
#include <array>

using Obj = QJsonObject;
using Page = QWebEnginePage;
using Permission = QWebEnginePermission;

// A Qt több szálról is üzenhet. Szöveget és forrásútvonalat nem tárolunk.
struct QtNotice {
    int code;
    qsizetype length;
};
static std::mutex noticeLock;
static std::array<QtNotice, 128> notices;
static size_t noticeCount = 0;
static QtMessageHandler previousHandler = nullptr;
static void onNotice(QtMsgType code, const QMessageLogContext &, const QString &message) {
    std::unique_lock lock(noticeLock, std::try_to_lock);
    if (lock && noticeCount < notices.size())
        notices[noticeCount++] = {int(code), message.size()};
}
static void appendNotices(QJsonArray &events) {
    std::array<QtNotice, 128> copy;
    size_t count;
    {
        std::lock_guard lock(noticeLock);
        count = noticeCount;
        std::copy_n(notices.begin(), count, copy.begin());
        noticeCount = 0;
    }
    for (size_t i = 0; i < count; ++i) {
        events.append(
            Obj{{"event", "qt_message"}, {"code", copy[i].code}, {"text_length", qint64(copy[i].length)}});
    }
}

class Offline final : public QWebEngineUrlRequestInterceptor {
  public:
    std::atomic<int> blocked{0};
    void interceptRequest(QWebEngineUrlRequestInfo &request) override {
        const auto scheme = request.requestUrl().scheme();
        if (scheme != "about" && scheme != "data" && scheme != "blob") {
            ++blocked;
            request.block(true);
        }
    }
};

class QuietPage final : public Page {
  public:
    using Page::Page;
    std::function<void(int, int, int)> console;
    void javaScriptConsoleMessage(JavaScriptConsoleMessageLevel level, const QString &message, int line,
                                  const QString &) override {
        if (console)
            console(int(level), int(message.size()), line);
    }
};

static QScreen *currentScreen() {
    auto screen = QGuiApplication::screenAt(QCursor::pos());
    return screen ? screen : QGuiApplication::primaryScreen();
}

class Widgets final : public QObject {
  public:
    QJsonArray events;

  private:
    bool closing = false;
    Ui::Main main{};
    Ui::Drawer settings{};
    Ui::Quick chat{};
    QWidget window, quick, overlay, background;
    QFrame *drawer{}, *shade{};
    ContentEdge *edge{};
    QLabel *translation{}, *backdrop{};
    QWebEngineProfile *profile{};
    QWebEngineView *view{};
    Page *page{};
    Offline offline;
    QSystemTrayIcon *tray{};
    QMenu menu;
    QAction *toggle{};
    QPointer<QMessageBox> dialog;
    QTimer hideTimer, refresh;
    QVariantAnimation switchAnimation;
    QElapsedTimer opened, armAge;
    QMap<int, Permission> pending;
    int permissionId = 0;
    bool isolated = true, armed = false, testMode = false;
    bool hidden() const { return !window.isVisible() || window.isMinimized(); }
    void relayout() {
        auto rect = main.content_surface->rect();
        bool narrow = rect.width() < 1200;
        drawer->setGeometry(rect);
        settings.settings_columns->setDirection(narrow ? QBoxLayout::TopToBottom : QBoxLayout::LeftToRight);
        settings.save_settings_button->setFixedWidth(narrow ? 200 : 284);
        settings.reset_defaults_button->setFixedWidth(narrow ? 218 : 288);
        if (drawer->isVisible())
            drawer->raise();
        edge->setGeometry(rect);
        edge->raise();
    }
    void quickLayout() {
        auto w = quick.width(), h = quick.height();
        int margin = h < 500 ? 12 : (h < 650 || w < 980 ? 16 : 36);
        int pad = h < 500 ? 16 : (h < 650 ? 20 : 28);
        backdrop->setGeometry(quick.rect());
        shade->setGeometry(quick.rect());
        chat.root_layout->setContentsMargins(margin, margin, margin, margin);
        chat.panel->setFixedWidth(qMin(860, qMax(1, w - 2 * margin)));
        chat.panel_layout->setContentsMargins(pad, pad, pad, pad);
        chat.panel_layout->setSpacing(h < 500 ? 12 : h < 650 ? 14 : 20);
        chat.text_input->setMinimumHeight(h < 650 ? qBound(64, h - 300, 124) : 220);
        bool narrow = chat.panel->width() < 640;
        chat.cancel_button->setText(narrow ? "" : "Bezárás");
        chat.button_row_layout->setDirection(narrow && !(h < 500 && chat.panel->width() >= 520)
                                                 ? QBoxLayout::TopToBottom
                                                 : QBoxLayout::LeftToRight);
    }
    void quickState(bool busy = false, const QString &message = {}) {
        chat.text_input->setReadOnly(busy);
        chat.cancel_button->setEnabled(!busy);
        chat.submit_button->setEnabled(!busy);
        chat.status_label->setText(message);
        chat.status_label->setVisible(!message.isEmpty());
    }
    void quickSubmit() {
        if (chat.text_input->isReadOnly())
            return;
        auto text = chat.text_input->toPlainText().trimmed();
        if (!text.isEmpty())
            quickState(true, "Fordítás folyamatban...");
        signal("submit_button", {{"text", text}});
    }
    void cancelPermissions() {
        for (auto &p : pending)
            if (p.isValid())
                p.deny();
        pending.clear();
        if (dialog)
            dialog->reject();
    }
    void visibility() {
        if (toggle)
            toggle->setText(hidden() ? "Megjelenítés" : "Eltüntetés");
        signal("visibility", {{"hidden", hidden()}});
    }
    bool eventFilter(QObject *o, QEvent *e) override {
        if (closing)
            return false;
        auto type = e->type();
        if ((o == drawer || o == chat.panel) && type == QEvent::Paint) {
            paintPanel(static_cast<QWidget *>(o));
            return true;
        }
        if (o == settings.monitoring_enabled && type == QEvent::Paint) {
            auto item = settings.monitoring_enabled;
            QPainter painter(item);
            painter.setRenderHint(QPainter::Antialiasing);
            qreal position = switchAnimation.state() == QAbstractAnimation::Running
                                 ? switchAnimation.currentValue().toReal()
                                 : qreal(item->isChecked());
            painter.setPen(Qt::NoPen);
            if (!item->isEnabled())
                painter.setOpacity(.45);
            painter.setBrush(item->isChecked() ? QColor("#898989") : QColor("#484848"));
            painter.drawRoundedRect(QRectF(1, 2, 54, 26), 13, 13);
            auto x = 4 + 26 * position;
            painter.setBrush(QColor(0, 0, 0, 25));
            painter.drawEllipse(QRectF(x, 5, 22, 22));
            painter.setBrush(QColor("#f1f1f1"));
            painter.drawEllipse(QRectF(x, 4, 22, 22));
            if (item->hasFocus()) {
                painter.setOpacity(1);
                painter.setPen(QPen(QColor("#a0a0a0"), 1, Qt::DotLine));
                painter.setBrush(Qt::NoBrush);
                painter.drawRoundedRect(QRectF(.5, .5, 55, 29), 14, 14);
            }
            return true;
        }
        if (o == &window) {
            if (type == QEvent::Close) {
                e->ignore();
                signal("close");
                return true;
            }
            if (type == QEvent::Show || type == QEvent::Hide || type == QEvent::WindowStateChange)
                visibility();
            if (type == QEvent::Show || type == QEvent::WindowActivate)
                signal("theme");
        }
        if (o == main.content_surface && (type == QEvent::Resize || type == QEvent::Show))
            relayout();
        if (o == view && type == QEvent::Resize) {
            QPainterPath edge;
            edge.addRoundedRect(QRectF(view->rect()), 19, 19);
            view->setMask(QRegion(edge.toFillPolygon().toPolygon()));
        }
        if (o == &quick && type == QEvent::Resize)
            quickLayout();
        if (o == &quick && type == QEvent::MouseButtonPress && !chat.text_input->isReadOnly() &&
            !chat.panel->geometry().contains(static_cast<QMouseEvent *>(e)->position().toPoint()))
            signal("cancel_button");
        if (o == &quick && type == QEvent::WindowDeactivate && opened.isValid() && opened.elapsed() >= 450)
            QTimer::singleShot(0, this, [this] {
                if (quick.isVisible() && !quick.isActiveWindow() && opened.elapsed() >= 450 &&
                    !chat.text_input->isReadOnly())
                    signal("cancel_button");
            });
        if (auto edit = qobject_cast<QLineEdit *>(o)) {
            if (type == QEvent::ShortcutOverride) {
                e->accept();
                return true;
            }
            if (type == QEvent::KeyPress) {
                auto k = static_cast<QKeyEvent *>(e);
                if (!k->isAutoRepeat())
                    signal("record", {{"field", edit->objectName()},
                                      {"key", int(k->nativeVirtualKey())},
                                      {"qtKey", k->key()},
                                      {"modifiers", k->modifiers().toInt()}});
                return true;
            }
            if (type == QEvent::MouseButtonPress) {
                auto ev = static_cast<QMouseEvent *>(e);
                if (ev->button() == Qt::BackButton || ev->button() == Qt::ForwardButton) {
                    edit->setFocus();
                    signal("record", {{"field", edit->objectName()},
                                      {"key", ev->button() == Qt::BackButton ? 5 : 6},
                                      {"modifiers", ev->modifiers().toInt()}});
                    return true;
                }
            }
        }
        if (type == QEvent::KeyPress) {
            auto k = static_cast<QKeyEvent *>(e);
            if ((o == &quick || o == chat.text_input) && chat.text_input->isReadOnly())
                return false;
            if (k->key() == Qt::Key_Escape) {
                if (o == &quick || o == chat.text_input)
                    signal("cancel_button");
                else
                    signal("escape");
                return true;
            }
            if (o == chat.text_input && (k->key() == Qt::Key_Return || k->key() == Qt::Key_Enter)) {
                auto mods = k->modifiers() & ~Qt::KeypadModifier;
                if (mods == Qt::ControlModifier) {
                    chat.text_input->insertPlainText("\n");
                    return true;
                }
                if (!mods) {
                    quickSubmit();
                    return true;
                }
            }
        }
        return false;
    }
    void connectControls(QWidget *root) {
        for (auto b : root->findChildren<QPushButton *>()) {
            b->setCursor(Qt::PointingHandCursor);
            connect(b, &QPushButton::clicked, this, [this, b] {
                if (b == chat.submit_button)
                    quickSubmit();
                else
                    signal(b->objectName());
            });
        }
        for (auto label : root->findChildren<QLabel *>()) {
            if (label->property("role") == "iconBadge") {
                int pad = int(label->width() * .26);
                label->setContentsMargins(pad, pad, pad, pad);
                label->setStyleSheet(
                    QString("background:qlineargradient(x1:0,y1:0,x2:1,y2:1,stop:0 #323232,stop:1 #242424);"
                            "border:1px solid #363636; border-radius:%1px;")
                        .arg(int(label->width() * .33)));
            }
        }
    }
    void web(const Obj &args) {
        QPointingDevice::primaryPointingDevice();
        profile = isolated ? new QWebEngineProfile : new QWebEngineProfile("GPTTranslator");
        if (!isolated) {
            QString base = args["browser"].toString();
            profile->setCachePath(base + "/cache");
            profile->setHttpCacheType(QWebEngineProfile::DiskHttpCache);
            profile->setHttpCacheMaximumSize(512 * 1024 * 1024);
            profile->setPersistentStoragePath(base + "/storage");
            profile->setPersistentCookiesPolicy(QWebEngineProfile::ForcePersistentCookies);
        }
        if (args["offline"].toBool())
            profile->setUrlRequestInterceptor(&offline);
        profile->setPersistentPermissionsPolicy(QWebEngineProfile::PersistentPermissionsPolicy::AskEveryTime);
        page = new QuietPage(profile, this);
        static_cast<QuietPage *>(page)->console = [this](int level, int length, int line) {
            if (events.size() < 100)
                signal("console", {{"level", level}, {"text_length", length}, {"line_number", line}});
        };
        page->setBackgroundColor(QColor("#171717"));
        view = new QWebEngineView(&window);
        view->setPage(page);
        view->setMinimumWidth(900);
        view->installEventFilter(this);
        delete main.content_layout->replaceWidget(main.browser, view);
        delete main.browser;
        main.browser = view;
        auto s = page->settings();
        using Web = QWebEngineSettings;
        for (auto attr : {Web::JavascriptEnabled, Web::LocalStorageEnabled, Web::Accelerated2dCanvasEnabled,
                          Web::WebGLEnabled, Web::FullScreenSupportEnabled})
            s->setAttribute(attr, true);
        for (auto attr :
             {Web::JavascriptCanAccessClipboard, Web::JavascriptCanPaste, Web::LocalContentCanAccessFileUrls,
              Web::LocalContentCanAccessRemoteUrls, Web::ScrollAnimatorEnabled})
            s->setAttribute(attr, false);
        connect(page, &Page::permissionRequested, this, [this](Permission p) {
            if (!p.isValid())
                return;
            pending.insert(++permissionId, p);
            signal("permission",
                   {{"id", permissionId},
                    {"origin", p.origin().toString()},
                    {"audio", p.permissionType() == Permission::PermissionType::MediaAudioCapture},
                    {"url", page->url().toString()}});
        });
        connect(page, &Page::loadStarted, this, [this] {
            cancelPermissions();
            signal("start");
        });
        connect(page, &Page::urlChanged, this,
                [this](const QUrl &u) { signal("url", {{"url", u.toString()}}); });
        connect(page, &Page::loadFinished, this,
                [this](bool ok) { signal("load", {{"ok", ok}, {"url", page->url().toString()}}); });
        connect(page, &Page::renderProcessTerminated, this, [this](auto, int code) {
            cancelPermissions();
            signal("terminated", {{"code", code}});
        });
        connect(page, &Page::recommendedStateChanged, this, [this] { signal("recommended"); });
        connect(&refresh, &QTimer::timeout, view, [this] { view->update(); });
    }
    bool captureReady() {
        if (!armed)
            return false;
        if (armAge.elapsed() >= 45000 || !settings.monitoring_enabled->isChecked() ||
            !settings.screen_clip_hotkey_enabled->isChecked()) {
            armed = false;
            signal("cancel_arm");
        }
        return armed;
    }
    bool testClipboard() const { return testMode && QGuiApplication::platformName() == "offscreen"; }
    void clipboard() {
        if ((isolated && !testClipboard()) || !captureReady())
            return;
        auto clip = QApplication::clipboard();
        if (!clip->mimeData() || !clip->mimeData()->hasImage())
            return;
        capture(clip->image());
    }
    void capture(const QImage &image) {
        if (image.isNull() || !captureReady())
            return;
        armed = false;
        QElapsedTimer time;
        time.start();
        QByteArray png;
        QBuffer buffer(&png);
        buffer.open(QIODevice::WriteOnly);
        if (qint64(image.width()) * image.height() <= 40000000 && image.save(&buffer, "PNG") &&
            png.size() <= 20 * 1024 * 1024)
            signal("image", {{"png", QString::fromLatin1(png.toBase64())},
                             {"image_width", image.width()},
                             {"image_height", image.height()},
                             {"image_bytes", png.size()},
                             {"image_encoding_ms", time.elapsed()}});
        else
            signal("oversize");
    }
    void buildTray() {
        if (tray || (!testMode && !QSystemTrayIcon::isSystemTrayAvailable()))
            return;
        tray = new QSystemTrayIcon(window.windowIcon(), this);
        tray->setToolTip("GPTTranslator");
        toggle = menu.addAction("Eltüntetés", this, [this] { signal("toggle"); });
        menu.addAction("Kilépés", this, [this] { signal("quit"); });
        tray->setContextMenu(&menu);
        connect(tray, &QSystemTrayIcon::activated, this, [this](auto reason) {
            if (reason == QSystemTrayIcon::DoubleClick)
                signal("toggle");
        });
        if (!testMode)
            tray->show();
    }

  public:
    void signal(QString name, Obj fields = {}) {
        if (closing)
            return;
        fields["event"] = name;
        events.append(fields);
    }
    explicit Widgets(const Obj &args) {
        isolated = args["isolated"].toBool();
        testMode = isolated && args["offline"].toBool();
        QFile style(":/style.qss");
        if (!style.open(QIODevice::ReadOnly))
            throw std::runtime_error("style.qss");
        auto theme = QString::fromUtf8(style.readAll());
        window.setWindowTitle("GPTTranslator");
        window.setWindowIcon(QIcon(":/icon.ico"));
        window.setAttribute(Qt::WA_StyledBackground);
        window.setMinimumSize(1080, 720);
        window.resize(1680, 900);
        main.setupUi(&window);
        main.top_status_label->setTextFormat(Qt::PlainText);
        main.top_status_label->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        drawer = new QFrame(main.content_surface);
        settings.setupUi(drawer);
        settings.overlay_opacity_value_label->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
        if (isolated && !testMode) {
            window.setWindowTitle("GPTTranslator – elkülönített teszt");
            settings.reset_defaults_button->setEnabled(false);
            for (auto item : {settings.type_out_hotkey_enabled, settings.screen_clip_hotkey_enabled,
                              settings.quick_chat_hotkey_enabled, settings.webview_gpu_acceleration_enabled})
                item->setEnabled(false);
        }
        edge = new ContentEdge(main.content_surface);
        drawer->installEventFilter(this);
        settings.status_label->setTextFormat(Qt::PlainText);
        settings.last_run_label->setTextFormat(Qt::PlainText);
        drawer->hide();
        auto monitor = settings.monitoring_enabled;
        monitor->installEventFilter(this);
        monitor->setCursor(Qt::PointingHandCursor);
        switchAnimation.setDuration(150);
        switchAnimation.setEasingCurve(QEasingCurve::InOutCubic);
        connect(&switchAnimation, &QVariantAnimation::valueChanged, monitor,
                [monitor] { monitor->update(); });
        connect(monitor, &QCheckBox::toggled, this, [this, monitor](bool checked) {
            auto from = switchAnimation.state() == QAbstractAnimation::Running
                            ? switchAnimation.currentValue().toReal()
                            : qreal(!checked);
            switchAnimation.stop();
            if (!monitor->isVisible())
                return;
            switchAnimation.setStartValue(from);
            switchAnimation.setEndValue(qreal(checked));
            switchAnimation.start();
        });
        settings.state_box->setContextMenuPolicy(Qt::CustomContextMenu);
        connect(settings.state_box, &QWidget::customContextMenuRequested, this, [this](QPoint pos) {
            auto m = new QMenu(&window);
            m->setAttribute(Qt::WA_DeleteOnClose);
            m->addAction(QIcon(":/document.png"), "Naplómappa megnyitása", this, [this] { signal("logs"); });
            m->popup(settings.state_box->mapToGlobal(pos));
        });
        connect(settings.overlay_opacity_slider, &QSlider::valueChanged, this, [this](int value) {
            settings.overlay_opacity_value_label->setText(QString::number(value) + "%");
        });
        for (auto edit :
             {settings.type_out_hotkey, settings.quick_chat_hotkey, settings.screen_clip_hotkey}) {
            edit->setContextMenuPolicy(Qt::NoContextMenu);
            edit->installEventFilter(this);
        }
        connect(qApp, &QApplication::focusChanged, this, [this](QWidget *, QWidget *now) {
            QString field;
            if (now && (now == settings.type_out_hotkey || now == settings.quick_chat_hotkey ||
                        now == settings.screen_clip_hotkey))
                field = now->objectName();
            signal("editor", {{"field", field}});
        });
        main.content_surface->installEventFilter(this);
        window.installEventFilter(this);
        quick.setWindowFlags(Qt::Tool | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint);
        quick.setAttribute(Qt::WA_TranslucentBackground);
        shade = new QFrame(&quick);
        shade->setProperty("role", "quickChatBackdrop");
        shade->setAttribute(Qt::WA_TransparentForMouseEvents);
        backdrop = new QLabel(&quick);
        backdrop->setScaledContents(true);
        backdrop->setAttribute(Qt::WA_TransparentForMouseEvents);
        auto blur = new QGraphicsBlurEffect(backdrop);
        blur->setBlurRadius(26);
        backdrop->setGraphicsEffect(blur);
        chat.setupUi(&quick);
        chat.panel->installEventFilter(this);
        chat.status_label->setTextFormat(Qt::PlainText);
        chat.root_layout->setSizeConstraint(QLayout::SetNoConstraint);
        chat.status_label->hide();
        chat.text_input->installEventFilter(this);
        quick.installEventFilter(this);
        qApp->setStyleSheet(theme);
        connectControls(&quick);
        connectControls(&window);
        overlay.setWindowFlags(Qt::Tool | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint |
                               Qt::WindowDoesNotAcceptFocus | Qt::WindowTransparentForInput);
        overlay.setAttribute(Qt::WA_ShowWithoutActivating);
        overlay.setAttribute(Qt::WA_TranslucentBackground);
        overlay.setAttribute(Qt::WA_TransparentForMouseEvents);
        auto overlayPanel = new QFrame(&overlay);
        overlayPanel->setObjectName("translationOverlayPanel");
        overlayPanel->setStyleSheet("#translationOverlayPanel {background:black; border-radius:18px;}");
        auto panelLayout = new QVBoxLayout(overlayPanel);
        panelLayout->setContentsMargins(22, 16, 22, 16);
        translation = new QLabel(overlayPanel);
        translation->setTextFormat(Qt::PlainText);
        translation->setWordWrap(true);
        translation->setAlignment(Qt::AlignCenter);
        translation->setStyleSheet("color:white; font-size:22px; font-weight:700;");
        panelLayout->addWidget(translation);
        auto l = new QVBoxLayout(&overlay);
        l->setContentsMargins(0, 0, 0, 0);
        l->addWidget(overlayPanel);
        hideTimer.setSingleShot(true);
        connect(&hideTimer, &QTimer::timeout, &overlay, &QWidget::hide);
        background.setWindowFlags(Qt::Tool | Qt::FramelessWindowHint | Qt::WindowDoesNotAcceptFocus |
                                  Qt::WindowTransparentForInput);
        background.setAttribute(Qt::WA_ShowWithoutActivating);
        background.setWindowOpacity(0.01);
        auto layout = new QVBoxLayout(&background);
        layout->setContentsMargins(0, 0, 0, 0);
        web(args);
        if (!isolated)
            buildTray();
        if (!isolated || testClipboard())
            connect(QApplication::clipboard(), &QClipboard::dataChanged, this, &Widgets::clipboard);
        relayout();
    }
    ~Widgets() {
        // A QWidget destruktora Hide és fókuszeseményeket is kiválthat. A menü
        // QAction elemei ilyenkor már megszűnhettek. Először az összes kapcsolatot
        // bontjuk, amíg az ablak és a tálca minden vezérlője még érvényes.
        closing = true;
        refresh.stop();
        hideTimer.stop();
        switchAnimation.stop();
        QObject::disconnect(qApp, nullptr, this, nullptr);
        if (!isolated || testClipboard())
            QObject::disconnect(QApplication::clipboard(), nullptr, this, nullptr);
        for (auto root : {&window, &quick, &overlay, &background}) {
            root->removeEventFilter(this);
            for (auto child : root->findChildren<QObject *>()) {
                child->removeEventFilter(this);
                QObject::disconnect(child, nullptr, this, nullptr);
            }
        }
        if (tray) {
            tray->hide();
            tray->setContextMenu(nullptr);
            delete tray;
            tray = nullptr;
        }
        toggle = nullptr;
        cancelPermissions();
        QObject::disconnect(page, nullptr, this, nullptr);
        window.hide();
        quick.hide();
        overlay.hide();
        background.hide();
        delete view;
        delete page;
        delete profile;
    }
    Obj invoke(const QString &op, const Obj &p) {
        const auto text = p["text"].toString();
        const auto flag = p["value"].toBool();
        if (op == "info")
            return {{"hidden", hidden()},
                    {"url", page->url().toString()},
                    {"drawer", drawer->isVisible()},
                    {"dialog", dialog && dialog->isVisible()},
                    {"permissions", pending.size()},
                    {"updates", view->updatesEnabled()},
                    {"frozen", page->lifecycleState() == Page::LifecycleState::Frozen},
                    {"host", view->parentWidget() == &background},
                    {"browserFocus", view->focusPolicy() != Qt::NoFocus},
                    {"scrollX", settings.drawer_scroll->horizontalScrollBar()->maximum()},
                    {"quickText", testMode ? chat.text_input->toPlainText() : QString()},
                    {"stagingControlsLocked", !settings.reset_defaults_button->isEnabled() &&
                                                  !settings.type_out_hotkey_enabled->isEnabled() &&
                                                  !settings.quick_chat_hotkey_enabled->isEnabled() &&
                                                  !settings.screen_clip_hotkey_enabled->isEnabled() &&
                                                  !settings.webview_gpu_acceleration_enabled->isEnabled()},
                    {"quick", quick.isVisible()},
                    {"tray", bool(tray)},
                    {"platform", QGuiApplication::platformName()},
                    {"testClipboard", testClipboard()},
                    {"private", profile->isOffTheRecord()},
                    {"clipboard",
                     page->settings()->testAttribute(QWebEngineSettings::JavascriptCanAccessClipboard)},
                    {"blocked", offline.blocked.load()},
                    {"pid", page->renderProcessPid()},
                    {"visible", page->isVisible()},
                    {"active", page->lifecycleState() == Page::LifecycleState::Active},
                    {"refresh", refresh.isActive() ? refresh.interval() : 0},
                    {"aligned", drawer->geometry() == main.content_surface->rect() &&
                                    edge->geometry() == main.content_surface->rect()},
                    {"oneColumn", settings.settings_columns->direction() == QBoxLayout::TopToBottom},
                    {"overlay", overlay.isVisible()},
                    {"plain", translation->textFormat() == Qt::PlainText},
                    {"title", window.windowTitle()},
                    {"status", main.top_status_label->text()},
                    {"focus", qApp->focusWidget() ? qApp->focusWidget()->objectName() : QString()},
                    {"width", window.width()},
                    {"height", window.height()},
                    {"qt", qVersion()},
                    {"hwnd", qint64(window.winId())}};
        if (op == "form" || op == "fill") {
            Obj data;
            for (auto item : drawer->findChildren<QCheckBox *>()) {
                auto name = item->objectName();
                if (op == "fill")
                    item->setChecked(p[name].toBool());
                data[name] = item->isChecked();
            }
            if (op == "fill") {
                settings.prompt_template->setPlainText(p["prompt_template"].toString());
                drawer->setProperty("readyTimeout", p["page_ready_timeout_ms"].toInt());
                settings.overlay_duration_seconds->setValue(p["overlay_duration_seconds"].toInt());
                settings.overlay_opacity_slider->setValue(p["overlay_opacity_percent"].toInt());
            }
            data["prompt_template"] = settings.prompt_template->toPlainText();
            data["page_ready_timeout_ms"] = drawer->property("readyTimeout").toInt();
            data["overlay_duration_seconds"] = settings.overlay_duration_seconds->value();
            data["overlay_opacity_percent"] = settings.overlay_opacity_slider->value();
            for (auto e : {settings.type_out_hotkey, settings.quick_chat_hotkey, settings.screen_clip_hotkey})
                data[e->objectName()] = e->property("binding").toString();
            return data;
        }
        if (op == "binding") {
            if (auto e = drawer->findChild<QLineEdit *>(p["field"].toString())) {
                e->setProperty("binding", p["raw"].toString());
                e->setText(text);
            }
        } else if (op == "js" || (op == "testPage" && testMode)) {
            if (op == "js" && page->url().toString() != p["url"].toString())
                return {{"ok", false}};
            int id = p["id"].toInt();
            QPointer<Widgets> target(this);
            auto world =
                (op == "testPage" && flag) ? QWebEngineScript::MainWorld : QWebEngineScript::ApplicationWorld;
            page->runJavaScript(text, world, [target, id](const QVariant &value) {
                if (target && id)
                    target->signal("js", {{"id", id}, {"data", QJsonValue::fromVariant(value)}});
            });
            return {{"ok", true}};
        } else if (op == "navigate") {
            if (p["fixture"].isString() && isolated)
                page->setHtml(p["fixture"].toString(), QUrl(text));
            else if (flag)
                view->reload();
            else
                view->load(QUrl(text));
        } else if (op == "lifecycle") {
            bool host = p["host"].toBool();
            bool visible = p["visible"].toBool();
            if (host != (view->parentWidget() == &background)) {
                if (host) {
                    auto screen = window.screen()->virtualGeometry();
                    background.setGeometry(screen.right() + 120, screen.top() + 120, qMax(view->width(), 900),
                                           qMax(view->height(), 600));
                    background.layout()->addWidget(view);
                } else {
                    main.content_layout->addWidget(view);
                    drawer->raise();
                    edge->raise();
                }
            }
            if (visible)
                page->setLifecycleState(Page::LifecycleState::Active);
            background.setVisible(host && visible);
            view->setVisible(visible);
            view->setUpdatesEnabled(visible);
            page->setVisible(visible);
            if (!visible)
                page->setLifecycleState(page->recommendedState() == Page::LifecycleState::Active
                                            ? Page::LifecycleState::Active
                                            : Page::LifecycleState::Frozen);
            auto interval = p["interval"].toInt();
            if (!interval)
                refresh.stop();
            else if (!refresh.isActive() || refresh.interval() != interval)
                refresh.start(interval);
        } else if (op == "show") {
            if (window.isMinimized())
                window.setWindowState(window.windowState() & ~Qt::WindowMinimized);
            window.show();
            window.raise();
            window.activateWindow();
        } else if (op == "hide")
            window.hide();
        else if (op == "drawer") {
            relayout();
            if (auto proxy = view->focusProxy()) {
                auto saved = proxy->property("gptTranslatorFocusPolicy");
                if (!saved.isValid()) {
                    saved = int(proxy->focusPolicy());
                    proxy->setProperty("gptTranslatorFocusPolicy", saved);
                }
                proxy->setFocusPolicy(flag ? Qt::NoFocus : Qt::FocusPolicy(saved.toInt()));
            }
            view->setFocusPolicy(flag ? Qt::NoFocus : Qt::StrongFocus);
            drawer->setVisible(flag);
            if (flag) {
                drawer->raise();
                edge->raise();
                settings.close_drawer_button->setFocus();
            } else
                view->setFocus();
        } else if (op == "status") {
            main.top_status_label->setText(text);
            main.top_status_label->setToolTip(text);
            settings.status_label->setText(text);
            if (p.contains("last"))
                settings.last_run_label->setText(p["last"].toString());
        } else if (op == "message") {
            auto m = new QMessageBox(QMessageBox::Warning, "GPTTranslator", text, QMessageBox::Ok, &window);
            m->setTextFormat(Qt::PlainText);
            m->setAttribute(Qt::WA_DeleteOnClose);
            m->open();
        } else if (op == "testWarningBox" && testMode) {
            for (auto box : window.findChildren<QMessageBox *>()) {
                if (box->isVisible() && box->icon() == QMessageBox::Warning) {
                    const auto message = box->text();
                    box->accept();
                    return {{"text", message}};
                }
            }
        } else if (op == "ask") {
            if (dialog || pending.isEmpty())
                return {};
            dialog = new QMessageBox(&window);
            dialog->setWindowTitle("GPTTranslator");
            dialog->setTextFormat(Qt::PlainText);
            dialog->setText(text);
            dialog->setInformativeText(p["detail"].toString());
            dialog->setIconPixmap(QIcon(":/microphone.png").pixmap(40, 40));
            auto yes = dialog->addButton("Engedélyezés", QMessageBox::AcceptRole);
            auto no = dialog->addButton("Tiltás", QMessageBox::RejectRole);
            dialog->setDefaultButton(no);
            dialog->setEscapeButton(no);
            dialog->setWindowModality(Qt::WindowModal);
            dialog->setStyleSheet(
                "QMessageBox{background:#212121;color:#ececec;}"
                "QMessageBox QLabel{color:#ececec;}"
                "QMessageBox QPushButton{background:#303030;color:#ececec;border:1px solid #484848;"
                "border-radius:8px;padding:9px 16px;min-width:94px;}"
                "QMessageBox QPushButton:hover{background:#3c3c3c;}"
                "QMessageBox QPushButton:focus{border:1px solid #b2b2b2;}");
            dialog->setAttribute(Qt::WA_DeleteOnClose);
            connect(dialog, &QMessageBox::finished, this, [this, yes](int) {
                bool accepted = dialog && dialog->clickedButton() == yes;
                dialog = nullptr;
                signal("decision", {{"accepted", accepted}, {"url", page->url().toString()}});
            });
            dialog->open();
        } else if (op == "resolve") {
            auto it = pending.find(p["id"].toInt());
            if (it != pending.end()) {
                auto requested = it.value();
                pending.erase(it);
                if (requested.isValid()) {
                    if (flag && page->url().toString() == p["url"].toString() &&
                        requested.permissionType() == Permission::PermissionType::MediaAudioCapture)
                        requested.grant();
                    else
                        requested.deny();
                }
            }
        } else if (op == "notice" && tray && !isolated) {
            tray->showMessage("GPTTranslator", text, QSystemTrayIcon::Information, 3000);
        } else if (op == "arm") {
            armed = flag && (!isolated || testMode);
            if (armed)
                armAge.start();
        } else if (op == "testTray" && testMode) {
            buildTray();
            if (text == "close")
                window.close();
            else if (text == "double")
                tray->activated(QSystemTrayIcon::DoubleClick);
            else if (text == "toggle")
                toggle->trigger();
            else if (text == "exit")
                menu.actions().last()->trigger();
            return {{"action", toggle->text()}};
        } else if (op == "copy" && (!isolated || testClipboard())) {
            QSignalBlocker blocker(QApplication::clipboard());
            QApplication::clipboard()->setText(text);
        } else if (op == "overlay") {
            hideTimer.stop();
            if (text.isEmpty())
                overlay.hide();
            else {
                auto rect = currentScreen()->availableGeometry();
                overlay.setWindowOpacity(qBound(1, p["opacity"].toInt(), 100) / 100.);
                translation->setFixedWidth(qBound(420, int(rect.width() * .7), 1100) - 44);
                translation->setText(text);
                translation->adjustSize();
                translation->parentWidget()->adjustSize();
                overlay.adjustSize();
                overlay.move(rect.x() + qMax(0, (rect.width() - overlay.width()) / 2),
                             rect.y() + qMax(28, int(rect.height() * .045)));
                overlay.show();
                overlay.raise();
                if (int ms = p["ms"].toInt())
                    hideTimer.start(qMax(1000, ms));
                return {{"hwnd", qint64(overlay.winId())}};
            }
        } else if (op == "testOverlay" && testMode) {
            auto area = currentScreen()->availableGeometry();
            return {{"visible", overlay.isVisible()},
                    {"timeout", hideTimer.isActive() ? hideTimer.interval() : 0},
                    {"opacity", overlay.windowOpacity()},
                    {"text", translation->text()},
                    {"plain", translation->textFormat() == Qt::PlainText},
                    {"transparent", overlay.testAttribute(Qt::WA_TransparentForMouseEvents)},
                    {"top", overlay.y() - area.y()},
                    {"left", overlay.x() - area.x()},
                    {"width", overlay.width()},
                    {"screenWidth", area.width()},
                    {"screenHeight", area.height()}};
        } else if (op == "quick") {
            if (!flag) {
                quick.hide();
                backdrop->clear();
                chat.text_input->clear();
                quickState();
            } else {
                auto screen = currentScreen();
                auto g = screen->geometry();
                if (!isolated) {
                    auto pix = screen->grabWindow(0).scaled((g.size() / 2).expandedTo({320, 240}),
                                                            Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
                    backdrop->setPixmap(pix);
                } else if (testMode && p.contains("width")) {
                    g = QRect(0, 0, p["width"].toInt(), p["height"].toInt());
                    QPixmap pix(g.size() / 2);
                    QPainter painter(&pix);
                    QLinearGradient gradient(0, 0, pix.width(), pix.height());
                    gradient.setColorAt(0, QColor("#555555"));
                    gradient.setColorAt(1, QColor("#242424"));
                    painter.fillRect(pix.rect(), gradient);
                    painter.setPen(Qt::NoPen);
                    painter.setBrush(QColor("#383838"));
                    painter.drawRoundedRect(QRectF(20, 20, g.width() * .11, g.height() * .43), 12, 12);
                    painter.setBrush(QColor("#484848"));
                    painter.drawRoundedRect(QRectF(g.width() * .15, 20, g.width() * .32, g.height() * .15),
                                            12, 12);
                    painter.end();
                    backdrop->setPixmap(pix);
                }
                quick.setGeometry(g);
                quickLayout();
                quickState(testMode && p["busy"].toBool(), testMode ? p["message"].toString() : QString());
                chat.text_input->setPlainText(text);
                chat.text_input->moveCursor(QTextCursor::End);
                opened.restart();
                quick.show();
                quick.raise();
                quick.activateWindow();
                quick.windowHandle()->requestActivate();
                chat.text_input->setFocus();
                for (int delay : {0, 40})
                    QTimer::singleShot(delay, chat.text_input, [this] {
                        if (quick.isVisible())
                            chat.text_input->setFocus();
                    });
                return {{"hwnd", qint64(quick.winId())}};
            }
        } else if (op == "error") {
            quickState(false, text);
            chat.text_input->setFocus();
        } else if (op == "testProfile" && testMode) {
            // A Chromium azonos lapon felhasználhatja az előző médiadöntést.
            cancelPermissions();
            refresh.stop();
            main.browser = new QWidget(main.content_surface);
            delete main.content_layout->replaceWidget(view, main.browser);
            delete view;
            delete page;
            delete profile;
            web({{"offline", true}});
            view->show();
        } else if (op == "testDialog" && testMode && dialog) {
            if (text == "escape" || text == "default") {
                QKeyEvent key(QEvent::KeyPress, text == "escape" ? Qt::Key_Escape : Qt::Key_Return,
                              Qt::NoModifier);
                QApplication::sendEvent(dialog, &key);
            } else if (text == "close")
                dialog->close();
            else
                for (auto button : dialog->buttons()) {
                    if (button->text() == text) {
                        button->click();
                        break;
                    }
                }
        } else if (op == "testPointer" && testMode) {
            auto target = view->focusProxy() ? view->focusProxy() : view;
            QPointF pos(p["x"].toInt(), p["y"].toInt());
            auto send = [&](QEvent::Type type, Qt::MouseButton button, Qt::MouseButtons held) {
                QMouseEvent event(type, pos, target->mapToGlobal(pos), button, held, Qt::NoModifier);
                QApplication::sendEvent(target, &event);
            };
            send(QEvent::MouseMove, Qt::NoButton, Qt::NoButton);
            if (flag) {
                send(QEvent::MouseButtonPress, Qt::LeftButton, Qt::LeftButton);
                send(QEvent::MouseButtonRelease, Qt::LeftButton, Qt::NoButton);
            }
        } else if (op == "testSettings" && testMode) {
            auto area = settings.drawer_scroll;
            auto viewport = area->viewport();
            auto original = area->verticalScrollBar()->value();
            auto buttons = drawer->findChildren<QCheckBox *>();
            QList<QWidget *> controls{settings.prompt_template,        settings.type_out_hotkey,
                                      settings.screen_clip_hotkey,     settings.quick_chat_hotkey,
                                      settings.overlay_opacity_slider, settings.overlay_duration_seconds};
            for (auto item : buttons)
                controls << item;
            QStringList inaccessible;
            for (auto item : controls) {
                // A szerkesztőknél az ensureWidgetVisible csak a szövegkurzorig görget.
                // Az egész mezőt, a léptetőgombokkal együtt lehessen elérni.
                auto center = item->mapTo(area->widget(), item->rect().center());
                area->verticalScrollBar()->setValue(center.y() - viewport->height() / 2);
                if (!item->isVisible() || !item->isEnabled() ||
                    !viewport->rect().contains(QRect(item->mapTo(viewport, QPoint()), item->size())))
                    inaccessible << item->objectName();
                if (auto checkbox = qobject_cast<QCheckBox *>(item))
                    checkbox->click();
            }
            area->verticalScrollBar()->setValue(original);
            return {{"buttons", int(buttons.size())},
                    {"inaccessible", QJsonArray::fromStringList(inaccessible)}};
        } else if (op == "testSide" && testMode) {
            if (auto edit = drawer->findChild<QLineEdit *>(text)) {
                auto button = flag ? Qt::ForwardButton : Qt::BackButton;
                QPointF pos = edit->rect().center();
                QMouseEvent event(QEvent::MouseButtonPress, pos, edit->mapToGlobal(pos), button, button,
                                  Qt::KeyboardModifiers(p["mods"].toInt()));
                QApplication::sendEvent(edit, &event);
            }
        } else if (op == "testKey" && testMode) {
            auto target =
                text.isEmpty() ? static_cast<QWidget *>(chat.text_input) : window.findChild<QWidget *>(text);
            if (target) {
                QKeyEvent key(QEvent::KeyPress, p["key"].toInt(), Qt::KeyboardModifiers(p["mods"].toInt()), 0,
                              p["vk"].toInt(), 0, QString(), p["repeat"].toBool());
                QApplication::sendEvent(target, &key);
            }
        } else if (op == "testWarning" && testMode) {
            qWarning().noquote().nospace() << text;
        } else if (op == "testQuickLayout" && testMode) {
            bool inside = quick.isVisible() && quick.rect().contains(chat.panel->geometry());
            const QList<QWidget *> controls{chat.title_label,   chat.hint_label,    chat.text_input,
                                            chat.cancel_button, chat.submit_button, chat.status_label};
            for (auto w : controls)
                if (w->isVisible() &&
                    !chat.panel->rect().contains(QRect(w->mapTo(chat.panel, QPoint()), w->size())))
                    inside = false;
            bool separate = true;
            QList<QRect> rows;
            for (int i = 0; i < chat.panel_layout->count(); ++i) {
                auto w = chat.panel_layout->itemAt(i)->widget();
                if (!w || !w->isVisible())
                    continue;
                for (const auto &row : rows)
                    if (row.intersects(w->geometry()))
                        separate = false;
                rows << w->geometry();
            }
            auto panel = chat.panel->geometry();
            return {{"size", QJsonArray{quick.width(), quick.height()}},
                    {"panel", QJsonArray{panel.x(), panel.y(), panel.width(), panel.height()}},
                    {"controls_inside", inside},
                    {"rows_without_overlap", separate},
                    {"busy", chat.text_input->isReadOnly() && !chat.submit_button->isEnabled() &&
                                 !chat.cancel_button->isEnabled()},
                    {"message", chat.status_label->text()},
                    {"submit_button_full_height",
                     chat.submit_button->height() >= chat.submit_button->minimumSizeHint().height()}};
        } else if (op == "snapshot" && testMode) {
            QWidget *target = p["panel"].toBool() ? chat.panel : (p["quick"].toBool() ? &quick : &window);
            return {{"ok", target->grab().save(text)}};
        } else if (op == "size" && isolated)
            window.resize(p["width"].toInt(), p["height"].toInt());
        else if (op == "click" && isolated) {
            if (auto b = window.findChild<QPushButton *>(text))
                b->click();
            else if (auto qb = quick.findChild<QPushButton *>(text))
                qb->click();
        } else if (op == "testImage" && testClipboard()) {
            QApplication::clipboard()->setImage(
                QImage::fromData(QByteArray::fromBase64(text.toLatin1()), "PNG"));
        } else if (op == "testOversize" && testClipboard()) {
            QImage large(8001, 5000, QImage::Format_Mono);
            large.fill(0);
            QApplication::clipboard()->setImage(large);
        } else if (op == "testClipboard" && testClipboard()) {
            auto clip = QApplication::clipboard();
            if (p.contains("text"))
                clip->setText(text);
            return {{"text", clip->text()}, {"armed", armed}, {"offscreen", true}};
        } else if (op == "sample" && testMode) {
            QImage image(550, 120, QImage::Format_RGB32);
            image.fill(Qt::white);
            QPainter painter(&image);
            QFont f("Arial");
            f.setPixelSize(64);
            painter.setFont(f);
            painter.drawText(20, 77, text);
            painter.end();
            QByteArray bytes;
            QBuffer buffer(&bytes);
            buffer.open(QIODevice::WriteOnly);
            image.save(&buffer, "PNG");
            return {{"png", QString::fromLatin1(bytes.toBase64())}};
        }
        return {};
    }
};

static std::unique_ptr<QApplication> app;
static std::unique_ptr<Widgets> widgets;
static std::unique_ptr<QLocalServer> server;
static std::map<QString, std::unique_ptr<QLockFile>> locks;
static Obj dispatch(const QString &op, const Obj &p) {
    auto name = p["name"].toString();
    if (op == "lock") {
        auto file = std::make_unique<QLockFile>(name);
        file->setStaleLockTime(0);
        if (!file->tryLock())
            return {{"ok", false}};
        locks.emplace(name, std::move(file));
        return {{"ok", true}};
    }
    if (op == "unlock") {
        locks.erase(name);
        return {};
    }
    if (op == "app") {
        static int argc = 1;
        static char arg[] = "GPTTranslator.exe";
        static char platform[] = "-platform";
        static char offscreen[] = "offscreen";
        static char *argv[] = {arg, nullptr, nullptr, nullptr};
        const auto flags = p["flags"].toString().toUtf8();
        if (!qputenv("QTWEBENGINE_CHROMIUM_FLAGS", flags) || qgetenv("QTWEBENGINE_CHROMIUM_FLAGS") != flags)
            return {{"flagsApplied", false}};
        if (p["offscreen"].toBool()) {
            argc = 3;
            argv[1] = platform;
            argv[2] = offscreen;
        }
        QCoreApplication::setLibraryPaths({p["plugins"].toString()});
        previousHandler = qInstallMessageHandler(onNotice);
        app = std::make_unique<QApplication>(argc, argv);
        if (QGuiApplication::platformName() == "offscreen") {
            const auto directory = QDir(qEnvironmentVariable("SystemRoot") + "/Fonts");
            for (const auto name : {"segoeui.ttf", "segoeuib.ttf", "segoeuis.ttf"})
                QFontDatabase::addApplicationFont(directory.filePath(name));
            app->setFont(QFont("Segoe UI", 10));
        }
        app->setQuitOnLastWindowClosed(false);
        app->setApplicationName("GPTTranslator");
        app->setApplicationDisplayName("GPTTranslator");
        return {{"platform", QGuiApplication::platformName()},
                {"flagsApplied", qgetenv("QTWEBENGINE_CHROMIUM_FLAGS") == flags}};
    }
    if (op == "notify") {
        QLocalSocket socket;
        socket.connectToServer(name);
        if (!socket.waitForConnected(1000))
            return {{"ok", false}};
        socket.write("show");
        socket.flush();
        socket.waitForBytesWritten(250);
        return {{"ok", true}};
    }
    if (op == "listen") {
        server = std::make_unique<QLocalServer>();
        server->setSocketOptions(QLocalServer::UserAccessOption);
        QObject::connect(server.get(), &QLocalServer::newConnection, server.get(), [] {
            while (auto s = server->nextPendingConnection()) {
                s->disconnectFromServer();
                s->deleteLater();
                if (widgets)
                    widgets->signal("activate");
            }
        });
        return {{"ok", server->listen(name)}};
    }
    if (op == "init") {
        widgets = std::make_unique<Widgets>(p);
        return {};
    }
    if (op == "shutdown") {
        server.reset();
        widgets.reset();
        if (app)
            app->sendPostedEvents(nullptr, QEvent::DeferredDelete);
        if (app) {
            app.reset();
            qInstallMessageHandler(previousHandler);
        }
        locks.clear();
        return {};
    }
    if (!widgets)
        return {};
    if (op == "step") {
        int delay = p["ms"].toInt();
        if (delay > 0 && widgets->events.isEmpty()) {
            QEventLoop loop;
            QTimer::singleShot(delay, Qt::PreciseTimer, &loop, &QEventLoop::quit);
            loop.exec();
        } else
            app->processEvents(QEventLoop::AllEvents, 3);
        app->sendPostedEvents(nullptr, QEvent::DeferredDelete);
        QJsonArray batch;
        widgets->events.swap(batch);
        appendNotices(batch);
        return {{"events", batch}};
    }
    return widgets->invoke(op, p);
}

// A kapott szöveg a következő hívásig él. A Rust ezt azonnal lemásolja.
extern "C" __declspec(dllexport) const char *qt_call(const char *op, const char *json) noexcept {
    static QByteArray bytes;
    try {
        auto args = QJsonDocument::fromJson(json).object();
        bytes = QJsonDocument(dispatch(QString::fromLatin1(op), args)).toJson(QJsonDocument::Compact);
        return bytes.constData();
    } catch (...) {
        return "{\"failure\":true}";
    }
}

#pragma once
#include <QtWidgets/QtWidgets>

// A WebEngine téglalapján az eredeti élsimított 20 képpontos keret látszik.
class ContentEdge final : public QWidget {
  public:
    explicit ContentEdge(QWidget *parent) : QWidget(parent) {
        setAttribute(Qt::WA_TransparentForMouseEvents);
        setAttribute(Qt::WA_NoSystemBackground);
        setFocusPolicy(Qt::NoFocus);
    }
    void paintEvent(QPaintEvent *) override {
        QPainter p(this);
        p.setRenderHint(QPainter::Antialiasing);
        QPainterPath outline, outside;
        outline.addRoundedRect(QRectF(rect()).adjusted(.5, .5, -.5, -.5), 20, 20);
        outside.setFillRule(Qt::OddEvenFill);
        outside.addRect(QRectF(rect()));
        outside.addPath(outline);
        p.fillPath(outside, QColor("#141414"));
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(QColor("#323232"), 1));
        p.drawPath(outline);
    }
};

// A gyors chat és a beállítások háttere azonos.
static void paintPanel(QWidget *panel) {
    QPainter p(panel);
    p.setRenderHint(QPainter::Antialiasing);
    auto rect = QRectF(panel->rect()).adjusted(.5, .5, -.5, -.5);
    auto w = rect.width(), h = rect.height();
    QPainterPath clip;
    clip.addRoundedRect(rect, 20, 20);
    p.setClipPath(clip);
    QLinearGradient base(rect.topLeft(), rect.bottomRight());
    base.setColorAt(0, QColor("#222222"));
    base.setColorAt(.47, QColor("#171717"));
    base.setColorAt(1, QColor("#1c1c1c"));
    p.fillPath(clip, base);

    QPainterPath top(QPointF(-1, -.5));
    top.lineTo(w * .29, -.5);
    top.cubicTo(w * .27, h * .29, w * .13, h * .2, -.5, h * .5);
    top.closeSubpath();
    QLinearGradient light(0, 0, w * .32, h * .35);
    light.setColorAt(0, QColor(100, 100, 100, 42));
    light.setColorAt(1, QColor(55, 55, 55, 8));
    p.fillPath(top, light);
    p.setPen(QPen(QColor(136, 136, 136, 17), 1));
    p.drawPath(top);

    QPainterPath diagonal(QPointF(w * .14, 0));
    diagonal.lineTo(w * .3, 0);
    diagonal.cubicTo(w * .19, h * .24, w * .12, h * .24, 0, h * .57);
    diagonal.lineTo(0, h * .38);
    diagonal.closeSubpath();
    p.fillPath(diagonal, QColor(110, 110, 110, 5));

    QPainterPath bottom(QPointF(-1, h * .72));
    bottom.cubicTo(w * .09, h * .69, w * .13, h * .97, w * .35, h + 1);
    bottom.lineTo(-1, h + 1);
    bottom.closeSubpath();
    QLinearGradient shade(0, h * .7, w * .27, h);
    shade.setColorAt(0, QColor(121, 121, 121, 21));
    shade.setColorAt(1, QColor(64, 64, 64, 5));
    p.fillPath(bottom, shade);
    p.drawPath(bottom);

    QPainterPath right(QPointF(w * .74, h + 1));
    right.cubicTo(w * .88, h * .73, w * .97, h * .98, w + 1, h * .65);
    right.lineTo(w + 1, h + 1);
    right.closeSubpath();
    p.fillPath(right, QColor(111, 111, 111, 14));
    p.drawPath(right);
    p.setClipping(false);
    p.setPen(QPen(QColor("#333333"), 1));
    p.setBrush(Qt::NoBrush);
    p.drawRoundedRect(rect, 20, 20);
}

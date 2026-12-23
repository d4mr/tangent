// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
#include <clang/AST/ExprObjC.h>
#include <clang/AST/RecursiveASTVisitor.h>
#include <clang/Frontend/CompilerInstance.h>
#include <clang/Tooling/Tooling.h>
#include <llvm/Support/JSON.h>
#include <llvm/Support/SaveAndRestore.h>

using namespace clang;

namespace {
// Only inspect the implementation and Tangent inline code. Walking every
// implementation in Chromium headers would duplicate most of the graph.
class Inspector : public RecursiveASTVisitor<Inspector> {
  using Base = RecursiveASTVisitor<Inspector>;
  SourceManager& sm;
  std::string caller;
  bool fullscreen = false;

  bool relevant(SourceLocation loc) const {
    if (loc.isInvalid())
      return false;
    loc = sm.getExpansionLoc(loc);
    if (sm.isWrittenInMainFile(loc))
      return true;
    auto path = sm.getFilename(loc);
    return path.contains("/tangent/browser/") ||
           path.ends_with("/tab_list_interface.h") ||
           path.contains("/chrome/browser/extensions/") ||
           path.contains("/chrome/browser/ui/extensions/") ||
           path.contains("/extensions/browser/");
  }

  void emit(SourceLocation loc,
            llvm::StringRef kind,
            llvm::StringRef name,
            llvm::StringRef detail = {}) {
    if (!relevant(loc))
      return;
    loc = sm.getExpansionLoc(loc);
    llvm::outs() << llvm::json::Value(llvm::json::Array{
                        sm.getFilename(loc), sm.getSpellingLineNumber(loc),
                        caller, kind, name, detail})
                 << '\n';
  }

  static const Expr* receiverBase(const ObjCPropertyRefExpr* property) {
    auto* base = property->getBase()->IgnoreParenImpCasts();
    if (auto* value = dyn_cast<OpaqueValueExpr>(base))
      return value->getSourceExpr()->IgnoreParenImpCasts();
    return base;
  }

  // A condition implies fullscreen if either side of a conjunction requires
  // the mask. Only the LHS can guard execution of the RHS itself.
  static bool requiresFullscreen(const Expr* expr) {
    auto* op = dyn_cast<BinaryOperator>(expr->IgnoreParenImpCasts());
    if (!op)
      return false;
    if (op->getOpcode() == BO_LAnd)
      return requiresFullscreen(op->getLHS()) ||
             requiresFullscreen(op->getRHS());
    if (op->getOpcode() != BO_And)
      return false;
    auto* flag = dyn_cast<DeclRefExpr>(op->getRHS()->IgnoreParenImpCasts());
    auto* properties =
        dyn_cast<PseudoObjectExpr>(op->getLHS()->IgnoreParenImpCasts());
    if (!flag || !properties ||
        flag->getDecl()->getNameAsString() != "NSWindowStyleMaskFullScreen")
      return false;
    auto* property =
        dyn_cast<ObjCPropertyRefExpr>(properties->getSyntacticForm());
    if (!property ||
        property->getGetterSelector().getAsString() != "styleMask" ||
        !property->isObjectReceiver())
      return false;
    auto* window = dyn_cast<PseudoObjectExpr>(receiverBase(property));
    if (!window)
      return false;
    auto* receiver = dyn_cast<ObjCPropertyRefExpr>(window->getSyntacticForm());
    if (!receiver || receiver->getGetterSelector().getAsString() != "window" ||
        !receiver->isObjectReceiver())
      return false;
    auto* self = dyn_cast<DeclRefExpr>(receiverBase(receiver));
    return self && self->getDecl()->getNameAsString() == "self";
  }

 public:
  explicit Inspector(SourceManager& manager) : sm(manager) {}

  bool TraverseDecl(Decl* decl) {
    if (!decl)
      return true;
    if (decl->getLocation().isValid() && !relevant(decl->getLocation()) &&
        !isa<NamespaceDecl, LinkageSpecDecl>(decl))
      return true;
    llvm::SaveAndRestore saved(caller);
    if (auto* f = dyn_cast<FunctionDecl>(decl)) {
      if (!f->isImplicit())
        caller = f->getQualifiedNameAsString();
      if (auto* m = dyn_cast<CXXMethodDecl>(f); m && m->isVirtual()) {
        for (auto* base : m->overridden_methods())
          emit(m->getLocation(), "override", base->getQualifiedNameAsString());
        if (m->getParent()->getNameAsString() == "TabListInterface" &&
            !isa<CXXDestructorDecl>(m))
          emit(m->getLocation(), "interface", m->getNameAsString());
      }
    } else if (auto* m = dyn_cast<ObjCMethodDecl>(decl)) {
      caller = m->getSelector().getAsString();
      emit(m->getLocation(), "objc", caller);
    }
    return Base::TraverseDecl(decl);
  }

  bool TraverseBinaryOperator(BinaryOperator* op) {
    if (op->getOpcode() != BO_LAnd)
      return Base::TraverseBinaryOperator(op);
    if (!TraverseStmt(op->getLHS()))
      return false;
    llvm::SaveAndRestore saved(fullscreen);
    fullscreen |= requiresFullscreen(op->getLHS());
    return TraverseStmt(op->getRHS());
  }

  static const Expr* negated(const Expr* expr) {
    auto* op = dyn_cast<UnaryOperator>(expr->IgnoreParenImpCasts());
    return op && op->getOpcode() == UO_LNot ? op->getSubExpr() : nullptr;
  }

  // Whether an open menu makes `result` false: a conjunction with
  // !trackingContextMenu.
  static bool falseForMenu(const Expr* result) {
    if (auto* op = dyn_cast<BinaryOperator>(result->IgnoreParenImpCasts()))
      return op->getOpcode() == BO_LAnd &&
             (falseForMenu(op->getLHS()) || falseForMenu(op->getRHS()));
    auto* inner = negated(result);
    return inner && readsMenu(inner);
  }

  // Every return of the function itself, not of a lambda or block inside it.
  static bool returnsFalseForMenu(const Stmt* stmt, bool& checks) {
    if (!stmt || isa<LambdaExpr, BlockExpr>(stmt))
      return true;
    if (auto* ret = dyn_cast<ReturnStmt>(stmt)) {
      const Expr* value = ret->getRetValue();
      if (!value)
        return false;
      if (falseForMenu(value))
        return checks = true;
      auto* literal = dyn_cast<CXXBoolLiteralExpr>(value->IgnoreParenImpCasts());
      return literal && !literal->getValue();
    }
    for (auto* child : stmt->children())
      if (!returnsFalseForMenu(child, checks))
        return false;
    return true;
  }

  // Follows a call one level: the function counts for what its body checks,
  // never for its name.
  static bool callIsFalseForMenu(const Expr* expr) {
    auto* call = dyn_cast<CallExpr>(expr->IgnoreParenImpCasts());
    auto* func = call ? call->getDirectCallee() : nullptr;
    bool checks = false;
    return func && returnsFalseForMenu(func->getBody(), checks) && checks;
  }

  static bool stopsForMenu(const Expr* condition) {
    condition = condition->IgnoreParenImpCasts();
    if (auto* op = dyn_cast<BinaryOperator>(condition))
      return op->getOpcode() == BO_LOr &&
             (stopsForMenu(op->getLHS()) || stopsForMenu(op->getRHS()));
    if (auto* inner = negated(condition))
      return callIsFalseForMenu(inner);
    return readsMenu(condition);
  }

  static bool readsMenu(const Expr* condition) {
    condition = condition->IgnoreParenImpCasts();
    if (auto* obj = dyn_cast<PseudoObjectExpr>(condition))
      condition = obj->getSyntacticForm();
    auto* prop = dyn_cast<ObjCPropertyRefExpr>(condition);
    return prop && prop->getGetterSelector().getAsString() == "trackingContextMenu";
  }

  bool VisitIfStmt(IfStmt* stmt) {
    const Stmt* body = stmt->getThen();
    if (auto* block = dyn_cast<CompoundStmt>(body); block && block->size() == 1)
      body = block->body_front();
    if (isa_and_nonnull<ReturnStmt>(body) && stmt->getCond() &&
        stopsForMenu(stmt->getCond()))
      emit(stmt->getIfLoc(), "menu-guard", "trackingContextMenu");
    return true;
  }

  bool VisitObjCMessageExpr(ObjCMessageExpr* msg) {
    auto selector = msg->getSelector().getAsString();
    if (selector == "checkForUpdates" || selector == "canCheckForUpdates") {
      if (auto* method = msg->getMethodDecl()) {
        auto* protocol = dyn_cast<ObjCProtocolDecl>(method->getDeclContext());
        if (protocol && protocol->getName() == "TangentSPUUpdater")
          emit(msg->getExprLoc(), "sparkle-check", selector);
      }
    }
    if (selector == "popUpContextMenu:withEvent:forView:" ||
        selector == "popUpContextMenu:withEvent:forView:withFont:" ||
        selector == "popUpMenuPositioningItem:atLocation:inView:") {
      auto* receiver = msg->getReceiverInterface();
      if (receiver && receiver->getNameAsString() == "NSMenu")
        emit(msg->getExprLoc(), "native-menu", selector);
    }
    if (selector == "currentSystemCursor")
      emit(msg->getExprLoc(), "cursor",
           fullscreen ? "fullscreen" : "unguarded");
    return true;
  }

  static bool isDerivedFrom(const CXXRecordDecl* record,
                            llvm::StringRef base_name) {
    if (!record)
      return false;
    if (record->getNameAsString() == base_name)
      return true;
    const CXXRecordDecl* def = record->getDefinition();
    if (!def)
      return false;
    for (const CXXBaseSpecifier& base : def->bases()) {
      if (auto* parent = base.getType()->getAsCXXRecordDecl()) {
        if (isDerivedFrom(parent, base_name))
          return true;
      }
    }
    return false;
  }

  static const Expr* unwrapArgExpr(const Expr* expr) {
    while (expr) {
      expr = expr->IgnoreParenImpCasts();
      if (auto* clean = dyn_cast<ExprWithCleanups>(expr)) {
        expr = clean->getSubExpr();
      } else if (auto* mat = dyn_cast<MaterializeTemporaryExpr>(expr)) {
        expr = mat->getSubExpr();
      } else if (auto* bind = dyn_cast<CXXBindTemporaryExpr>(expr)) {
        expr = bind->getSubExpr();
      } else if (auto* ctor = dyn_cast<CXXConstructExpr>(expr);
                 ctor && ctor->getNumArgs() >= 1 &&
                 (ctor->getNumArgs() == 1 ||
                  isa<CXXDefaultArgExpr>(ctor->getArg(1)))) {
        auto owner = ctor->getConstructor()->getParent()->getNameAsString();
        if (owner == "unique_ptr" || owner == "raw_ptr" ||
            owner == "scoped_refptr") {
          expr = ctor->getArg(0);
        } else {
          break;
        }
      } else if (auto* call = dyn_cast<CallExpr>(expr);
                 call && call->getDirectCallee() &&
                 call->getDirectCallee()->getNameAsString() == "move" &&
                 call->getNumArgs() == 1) {
        expr = call->getArg(0);
      } else {
        break;
      }
    }
    return expr;
  }

  static const CXXRecordDecl* unwrapPointeeRecord(QualType type) {
    type = type.getNonReferenceType().getCanonicalType();
    if (type->isPointerType())
      return type->getPointeeType()->getAsCXXRecordDecl();
    if (auto* spec = dyn_cast_or_null<ClassTemplateSpecializationDecl>(
            type->getAsCXXRecordDecl())) {
      auto name = spec->getNameAsString();
      if ((name == "unique_ptr" || name == "raw_ptr" ||
           name == "scoped_refptr") &&
          spec->getTemplateArgs().size() > 0 &&
          spec->getTemplateArgs()[0].getKind() == TemplateArgument::Type) {
        return spec->getTemplateArgs()[0]
            .getAsType()
            ->getAsCXXRecordDecl();
      }
    }
    return type->getAsCXXRecordDecl();
  }

  // The second argument when it is an enumerator itself, not a variable that
  // may hold one.
  static std::string eventKind(const CallExpr* expr) {
    if (expr->getNumArgs() < 2)
      return {};
    auto* ref = dyn_cast<DeclRefExpr>(expr->getArg(1)->IgnoreParenImpCasts());
    auto* kind = ref ? dyn_cast<EnumConstantDecl>(ref->getDecl()) : nullptr;
    return kind ? kind->getNameAsString() : std::string();
  }

  bool VisitCallExpr(CallExpr* expr) {
    auto* func = expr->getDirectCallee();
    if (!func) {
      if (auto* field = dyn_cast<MemberExpr>(expr->getCallee()->IgnoreParenImpCasts()))
        emit(expr->getExprLoc(), "indirect", field->getMemberDecl()->getQualifiedNameAsString(), eventKind(expr));
      if (auto* ref =
              dyn_cast<DeclRefExpr>(expr->getCallee()->IgnoreParenImpCasts()))
        emit(expr->getExprLoc(), "indirect", ref->getDecl()->getNameAsString());
      return true;
    }
    // The default visitor traverses the syntactic initializer list, which
    // still has overloaded template names. Read the resolved pair constructors.
    if (func->getNameAsString() == "MakeFixedFlatMap" && expr->getNumArgs()) {
      if (auto* entries = nested<InitListExpr>(expr->getArg(0))) {
        for (auto* entry : entries->inits()) {
          if (auto* row = nested<CXXConstructExpr>(entry))
            inspectHandler(row);
        }
      }
    }
    std::string detail;
    if (func->getNameAsString() == "AddToNewSplit" && expr->getNumArgs()) {
      const Expr* init = expr->getArg(0);
      while (init) {
        if (auto* list = dyn_cast<InitListExpr>(init)) {
          detail = std::to_string(list->getNumInits());
          break;
        }
        if (!isa<CXXConstructExpr, CXXBindTemporaryExpr,
                 MaterializeTemporaryExpr, CXXStdInitializerListExpr,
                 ImplicitCastExpr, ExprWithCleanups>(init) ||
            std::distance(init->child_begin(), init->child_end()) != 1)
          break;
        init = dyn_cast_or_null<Expr>(*init->child_begin());
      }
    }
    if (func->getNameAsString() == "make_unique")
      detail = expr->getType().getAsString();
    auto qname = func->getQualifiedNameAsString();
    if ((qname == "views::BubbleDialogDelegate::CreateBubble" ||
         qname == "views::BubbleDialogDelegate::CreateBubbleDeprecated" ||
         qname == "views::BubbleDialogDelegateView::CreateBubble") &&
        expr->getNumArgs() > 0) {
      const Expr* arg = unwrapArgExpr(expr->getArg(0));
      QualType arg_type = arg ? arg->getType() : expr->getArg(0)->getType();
      const CXXRecordDecl* record = unwrapPointeeRecord(arg_type);
      if (!isDerivedFrom(record, "LocationBarBubbleDelegateView")) {
        std::string target = record ? record->getQualifiedNameAsString()
                                    : arg_type.getAsString();
        emit(expr->getExprLoc(), "untyped-bubble", qname, target);
      }
    }
    if (qname == "views::DialogDelegate::CreateDialogWidget" &&
        expr->getNumArgs() > 0) {
      const Expr* arg = unwrapArgExpr(expr->getArg(0));
      QualType arg_type = arg ? arg->getType() : expr->getArg(0)->getType();
      const CXXRecordDecl* record = unwrapPointeeRecord(arg_type);
      std::string target = record ? record->getQualifiedNameAsString()
                                  : arg_type.getAsString();
      emit(expr->getExprLoc(), "untyped-dialog", qname, target);
    }
    emit(expr->getExprLoc(), "call", qname, detail);
    return true;
  }

  // A function table row is a pair constructed from an API name and a
  // handler. Keep both operands together, so swapping two handlers fails.
  template <typename T>
  static const T* nested(const Stmt* stmt) {
    if (!stmt)
      return nullptr;
    if (auto* result = dyn_cast<T>(stmt))
      return result;
    for (auto* child : stmt->children())
      if (auto* result = nested<T>(child))
        return result;
    return nullptr;
  }

  void inspectHandler(const CXXConstructExpr* expr) {
    auto* ctor = expr->getConstructor();
    if (expr->getNumArgs() == 2 &&
        ctor->getParent()->getNameAsString() == "pair") {
      auto* key = nested<StringLiteral>(expr->getArg(0));
      auto* target = nested<DeclRefExpr>(expr->getArg(1));
      if (key && key->isOrdinary() && target &&
          (key->getString().starts_with("tabs.") ||
           key->getString().starts_with("windows.")))
        emit(expr->getExprLoc(), "handler", key->getString(),
             target->getDecl()->getQualifiedNameAsString());
    }
  }

  bool VisitCXXConstructExpr(CXXConstructExpr* expr) {
    auto* ctor = expr->getConstructor();
    if (ctor->getParent()->getNameAsString() ==
            "LocationBarBubbleDelegateView" &&
        expr->getNumArgs() > 1 &&
        isa<CXXNullPtrLiteralExpr>(expr->getArg(1)->IgnoreParenImpCasts()))
      emit(expr->getExprLoc(), "null-page", ctor->getQualifiedNameAsString());
    return true;
  }

  bool VisitCXXStaticCastExpr(CXXStaticCastExpr* expr) {
    if (auto* c = expr->getType()->getPointeeCXXRecordDecl())
      if (c->getNameAsString() == "TabListBridge")
        emit(expr->getExprLoc(), "cast", c->getQualifiedNameAsString());
    return true;
  }

  bool VisitDeclRefExpr(DeclRefExpr* expr) {
    if (auto* func = dyn_cast<FunctionDecl>(expr->getDecl()))
      if (func->getQualifiedNameAsString().starts_with("tangent::") ||
          func->getQualifiedNameAsString().starts_with("TabStripModel::") ||
          func->getQualifiedNameAsString() == "views::MenuRunner::RunMenuAt")
        emit(expr->getExprLoc(), "reference", func->getQualifiedNameAsString());
    if (auto* var = dyn_cast<VarDecl>(expr->getDecl()))
      if (var->getNameAsString() == "kActiveContentsWebViewRetrievalId")
        emit(expr->getExprLoc(), "anchor-id", var->getQualifiedNameAsString());
    if (auto* constant = dyn_cast<EnumConstantDecl>(expr->getDecl()))
      emit(expr->getExprLoc(), "enum", constant->getQualifiedNameAsString());
    return true;
  }

  bool VisitMemberExpr(MemberExpr* expr) {
    if (isa<FieldDecl>(expr->getMemberDecl()))
      emit(expr->getExprLoc(), "field",
           expr->getMemberDecl()->getQualifiedNameAsString());
    return true;
  }
};

class Consumer : public ASTConsumer {
  void HandleTranslationUnit(ASTContext& ctx) override {
    Inspector(ctx.getSourceManager())
        .TraverseDecl(ctx.getTranslationUnitDecl());
  }
};

class Action : public ASTFrontendAction {
  std::unique_ptr<ASTConsumer> CreateASTConsumer(CompilerInstance&,
                                                 llvm::StringRef) override {
    return std::make_unique<Consumer>();
  }
};
}  // namespace

int main(int argc, char** argv) {
  auto files = llvm::makeIntrusiveRefCnt<FileManager>(FileSystemOptions());
  tooling::ToolInvocation tool({argv + 1, argv + argc},
                               std::make_unique<Action>(), files.get());
  return tool.run() ? 0 : 1;
}

(program 1.1.0
  [ (builtin serialiseData)
    [ [ (builtin constrData) (con integer 7) ]
      [ [ (force (builtin mkCons)) (con data (I 99)) ]
        [ (force (builtin tailList))
          [ (builtin unListData) (con data (List [I 0, I 1, I 2, I 3])) ] ] ] ] ]
)
